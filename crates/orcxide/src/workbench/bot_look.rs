// Look around in the window follows Orca (https://github.com/stablyai/orca), commit 51bdb5677:
//   src/main/bots/look-around/bot-look-around-runner.ts
//   src/shared/bots/look-around/bot-look-around.ts (which agents can be held to reads)
//   src/renderer/src/components/bots/BotUpNextSection.tsx
//   src/renderer/src/components/bots/BotLookAroundSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Look around: a background run of the agent of a bot that only reads, the Suggestions it leaves, and its settings.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    AGENTS, Bot, CodexLook, HomeChat, LOOK_FAILURES_TO_TURN_OFF, Look, LookEnd, LookEvery,
    LookNews, SUGGESTIONS_SHOWN, Suggestion, SuggestionStatus, find_command, look_now,
    model_arguments, run_claude_look, run_codex_look, suggestion_link_label,
};

use super::Workbench;
use super::bot_items::To;
use super::bot_page::BotPage;
use super::dialog::button;
use super::settings::switch;
use crate::i18n::{tr, trf};
use crate::launch::command_of;

/// How long a look may take.
const LIMIT: Duration = Duration::from_mins(10);
/// Time lost by the clock of the run past this means the computer slept in it.
const SLEPT: Duration = Duration::from_secs(10);

/// Whether the agent can be held to reads.
pub(super) fn looks_around(agent: &str) -> bool {
    matches!(agent, "claude" | "codex")
}

/// A word of a command line of a shell.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The arguments of a look: nothing of the owner's settings, only tools that read, and every use of one asked to
/// `orcxide bot look-guard`.
fn arguments(bot: &Bot, preamble: &Path, orcxide: &Path) -> Vec<String> {
    let guard = format!("{} bot look-guard", quoted(&orcxide.to_string_lossy()));
    let settings = serde_json::json!({"hooks": {"PreToolUse": [
        {"matcher": "*", "hooks": [{"type": "command", "command": guard}]}
    ]}});
    let mut words: Vec<String> = [
        "-p",
        "--tools",
        "Bash,Read,Grep,Glob",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--no-session-persistence",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-mode",
        "default",
    ]
    .map(str::to_owned)
    .to_vec();
    words.extend(["--settings".to_owned(), settings.to_string()]);
    words.push("--append-system-prompt-file".to_owned());
    words.push(preamble.to_string_lossy().into_owned());
    if let Some(model) = &bot.settings.model {
        words.extend(model_arguments(&bot.settings.agent, model));
    }
    words
}

/// A line of a list that takes a click.
fn line(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().sidebar_accent;
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .hover(move |line| line.bg(hover))
}

/// Why a look did not work, or a suggestion could not be acted on, in the user's language.
fn said(why: &str) -> String {
    match why {
        "The last look didn't finish." => tr("The last look didn't finish."),
        "The last look was stopped after 10 min." => tr("The last look was stopped after 10 min."),
        "The last look couldn't start." => tr("The last look couldn't start."),
        "orcxide stopped during the last look." => tr("orcxide stopped during the last look."),
        "The last look was missed because this computer was asleep." => {
            tr("The last look was missed because this computer was asleep.")
        }
        "That suggestion is no longer listed." => tr("That suggestion is no longer listed."),
        other => return other.to_owned(),
    }
    .to_owned()
}

/// What a suggestion's Start puts in the message box once the chat takes it.
pub(super) struct Unsent {
    home: PathBuf,
    words: String,
}

impl Workbench {
    fn look_of(&self, folder: &str) -> Option<Look> {
        let looks = self.bots.shown()?.looks();
        looks
            .get(folder)
            .inspect_err(|error| eprintln!("orcxide: the looks of {folder}: {error}"))
            .ok()
    }

    /// Read again what is known of the looks of the bot.
    pub(super) fn read_look(&mut self, folder: &str) {
        if let Some(look) = self.look_of(folder) {
            self.bots.looks.insert(folder.to_owned(), look);
        }
    }

    fn change_look<T>(
        &mut self,
        folder: &str,
        act: impl FnOnce(&mut Look) -> Result<T, String>,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        let looks = self.bots.shown()?.looks();
        let done = looks.change(folder, act);
        self.read_look(folder);
        cx.notify();
        match done {
            Ok(done) => Some(done),
            Err(error) => {
                if let Some(page) = self.page_mut() {
                    page.problem = Some(said(&error));
                }
                None
            }
        }
    }

    /// Give the message box what Start left, and start the look of the first bot that is owed one.
    pub(super) fn follow_looks(&mut self, window: &Window, cx: &mut Context<Self>) {
        // What the bots do on their own is done once, by the main window.
        if !self.bots.enabled || self.is_secondary() {
            return;
        }
        if self.bots.looks_closed.is_none() && !self.bots.list.is_empty() {
            self.bots.looks_closed = Some(look_now());
            self.close_abandoned_looks(cx);
        }
        if let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) {
            let before = self.bots.looks.get(&folder).cloned();
            self.read_look(&folder);
            if before.as_ref() != self.bots.looks.get(&folder) {
                cx.notify();
            }
        }
        let now = Timestamp::now();
        let zoned = now.to_zoned_datetime(TimeZone::system());
        for bot in self.bots.list.clone() {
            // Each bot has its own look, so one that runs does not hold back the others.
            let busy = self.bots.looking.contains(&bot.folder);
            if busy || bot.settings.paused || !looks_around(&bot.settings.agent) {
                continue;
            }
            let Some(mut look) = self.look_of(&bot.folder) else {
                continue;
            };
            if !look.setting.on {
                continue;
            }
            // Looks start one interval after its first conversation.
            if look.armed.is_none() && HomeChat::read(&bot.home).is_some() {
                let armed = |look: &mut Look| {
                    look.armed = Some(now.as_second());
                    Ok(look.clone())
                };
                let Some(changed) = self.change_look(&bot.folder, armed, cx) else {
                    continue;
                };
                look = changed;
            }
            if look.due(&zoned, &bot.folder).is_some() {
                self.start_look(bot, window, cx);
            }
        }
    }

    /// End the looks left running when orcxide was last closed.
    fn close_abandoned_looks(&mut self, cx: &mut Context<Self>) {
        for bot in self.bots.list.clone() {
            let open = |look: &Look| look.runs.iter().any(|run| run.ended.is_none());
            if self.bots.looking.contains(&bot.folder)
                || !self.look_of(&bot.folder).is_some_and(|look| open(&look))
            {
                continue;
            }
            let close = |look: &mut Look| {
                look.close_abandoned(look_now());
                Ok(())
            };
            self.change_look(&bot.folder, close, cx);
        }
    }

    pub(super) fn start_look(&mut self, bot: Bot, window: &Window, cx: &mut Context<Self>) {
        let now = look_now();
        let begun = |look: &mut Look| Ok((look.begin(now), look.prompt(now)));
        let Some((run, prompt)) = self.change_look(&bot.folder, begun, cx) else {
            return;
        };
        let Some(runner) = self.look_runner(&bot, &run, prompt) else {
            let end = |look: &mut Look| {
                look.end(&run, now, LookEnd::CouldNotStart);
                Ok(())
            };
            self.change_look(&bot.folder, end, cx);
            return;
        };
        self.bots.looking.insert(bot.folder.clone());
        cx.notify();
        let folder = bot.folder;
        let work = cx.background_spawn(async move {
            // The clock of the run stands still while the computer sleeps, that of the wall does not.
            let (wall, awake) = (SystemTime::now(), Instant::now());
            let end = runner();
            let wall = wall.elapsed().unwrap_or_default();
            let slept = wall.saturating_sub(awake.elapsed()) > SLEPT;
            if slept && end != LookEnd::Done {
                LookEnd::Asleep
            } else {
                end
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let end = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.looked(&folder, &run, end, window, cx);
            });
        })
        .detach();
    }

    /// Keep how the look ended and tell the owner of a failure that is news.
    fn looked(
        &mut self,
        folder: &str,
        run: &str,
        end: LookEnd,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.bots.looking.remove(folder);
        cx.notify();
        // Deleted while it ran: nothing is written to what is left of it.
        let Some(bot) = self.bots.shown().and_then(|store| store.get(folder).ok()) else {
            return;
        };
        let ended = |look: &mut Look| Ok(look.end(run, look_now(), end));
        let Some(Some(news)) = self.change_look(folder, ended, cx) else {
            return;
        };
        if bot.settings.muted || !bot.settings.notifications.could_not_finish {
            return;
        }
        let body = match news {
            LookNews::Failed => end.error().map_or_default(said),
            LookNews::TurnedOff => trf(
                "Look around turned off: the last {} looks failed. Turn it back on in Settings.",
                &[&LOOK_FAILURES_TO_TURN_OFF.to_string()],
            ),
        };
        self.show_notification(None, bot.name, body, window, cx);
    }

    /// What runs the look to its end, or nothing when its agent cannot be started.
    fn look_runner(
        &self,
        bot: &Bot,
        run: &str,
        prompt: String,
    ) -> Option<Box<dyn FnOnce() -> LookEnd + Send>> {
        let search = self.agent_path.clone().or_else(|| std::env::var_os("PATH"));
        let search = search.unwrap_or_default();
        let preamble = self.bots.shown().and_then(|store| {
            let written = store.write_preamble(bot);
            written
                .inspect_err(|e| eprintln!("orcxide: preamble: {e}"))
                .ok()
        })?;
        let codex = bot.settings.agent == "codex";
        let (program, head) = if codex {
            let agent = AGENTS.iter().find(|agent| agent.id == "codex")?;
            let own = self.agents.settings.get("codex");
            command_of(agent, own.and_then(|s| s.command.as_deref()), &search)?
        } else {
            (find_command("claude", &search)?, Vec::new())
        };
        let orcxide = std::env::current_exe().ok()?;
        // The look names its program bare: that of this process comes first, then where the agent was found.
        let own = orcxide.parent().map(Path::to_owned);
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            own.into_iter()
                .chain(std::env::split_paths(&search))
                .chain(std::env::split_paths(&inherited)),
        );
        let mut command = Command::new(program);
        command
            .args(head)
            .current_dir(&bot.home)
            .env("PATH", path.unwrap_or_else(|_| search.clone()))
            .env("ORCXIDE_CLI", &orcxide)
            .env(crate::cli::bot::look::RUN_KEY, run);
        if codex {
            let look = CodexLook {
                directory: bot.home.to_string_lossy().into_owned(),
                model: bot.settings.model.clone(),
                preamble: std::fs::read_to_string(preamble).ok()?,
                prompt,
            };
            Some(Box::new(move || run_codex_look(command, &look, LIMIT)))
        } else {
            command.args(arguments(bot, &preamble, &orcxide));
            Some(Box::new(move || run_claude_look(command, prompt, LIMIT)))
        }
    }

    /// "Look now".
    fn look_at_once(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let refusal = if self.bots.looking.contains(&bot.folder) {
            Some("Already looking around.")
        } else if bot.settings.paused {
            Some("Turn the bot on to look around.")
        } else {
            None
        };
        if let Some(page) = self.page_mut() {
            page.problem = refusal.map(|why| tr(why).to_owned());
        }
        if refusal.is_none() {
            self.start_look(bot, window, cx);
        }
        cx.notify();
    }

    /// Start: the request goes to the message box of the Home Chat, unsent.
    fn start_suggestion(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let resolve = |look: &mut Look| look.resolve(id, SuggestionStatus::Started, look_now());
        let Some(words) = self.change_look(&bot.folder, resolve, cx) else {
            return;
        };
        self.open_home_chat(&bot, window, cx);
        self.bots.unsent = Some(Unsent {
            home: bot.home,
            words,
        });
        self.give_unsent(window, cx);
    }

    /// Put what waits into the message box, once the chat takes it.
    pub(super) fn give_unsent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(unsent) = &self.bots.unsent else {
            return;
        };
        let bot = self.bots.list.iter().find(|bot| bot.home == unsent.home);
        let Some(bot) = bot.cloned() else {
            self.bots.unsent = None;
            return;
        };
        let To::Pane(view) = self.home_chat_of(&bot) else {
            return;
        };
        let words = unsent.words.clone();
        if let Some(chat) = self.chat.as_ref().filter(|chat| {
            self.panes
                .get(&chat.pane)
                .is_some_and(|pane| pane.view == view)
        }) {
            chat.composer.draft(&words, window, cx);
        } else if !view.read(cx).paste_unsent(&words) {
            return;
        }
        self.bots.unsent = None;
    }

    fn dismiss_suggestion(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let resolve = |look: &mut Look| look.resolve(id, SuggestionStatus::Dismissed, look_now());
        self.change_look(&folder, resolve, cx);
    }

    fn look_now_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let here = self.bot_here();
        let running = here.is_some_and(|bot| self.bots.looking.contains(&bot.folder));
        let label = if running {
            tr("Looking around")
        } else {
            tr("Look now")
        };
        button("look-now", label, false, cx)
            .debug_selector(|| "look-now".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.look_at_once(window, cx)))
    }

    /// "Suggestions" on the page of the bot.
    pub(super) fn suggestion_rows(
        &self,
        bot: &Bot,
        page: &BotPage,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let look = self.bots.looks.get(&bot.folder)?;
        let found = look.open(look_now());
        let on = look.setting.on && looks_around(&bot.settings.agent);
        if !on && found.is_empty() && !look.turned_off {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(tr("Suggestions")),
            )
            .when(on, |head| head.child(self.look_now_button(cx)));
        let shown = if page.all_suggestions {
            found.len()
        } else {
            SUGGESTIONS_SHOWN.min(found.len())
        };
        let hidden = found.len() - shown;
        let off = look.turned_off.then(|| {
            let count = orcxide_core::LOOK_FAILURES_TO_TURN_OFF.to_string();
            let said =
                "Look around turned off: the last {} looks failed. Turn it back on in Settings.";
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(trf(said, &[&count]))
        });
        let failed = look.runs.iter().rev().find(|run| run.ended.is_some());
        let failed = failed.and_then(|run| run.error.as_deref()).map(|why| {
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(said(why))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(head)
                .children(off)
                .children(failed)
                .children(
                    found
                        .into_iter()
                        .take(shown)
                        .map(|s| Self::suggestion_row(s, cx)),
                )
                .when(hidden > 0, |list| {
                    list.child(
                        line("more-suggestions", cx)
                            .child(trf("Show {} more", &[&hidden.to_string()]))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(page) = this.page_mut() {
                                    page.all_suggestions = true;
                                }
                                cx.notify();
                            })),
                    )
                }),
        )
    }

    fn suggestion_row(suggestion: &Suggestion, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let id = suggestion.id;
        let action = |name: &'static str, label: &'static str, primary: bool| {
            button(
                SharedString::from(format!("{name}-{id}")),
                label,
                primary,
                cx,
            )
            .debug_selector(move || format!("{name}-{id}"))
        };
        let link = suggestion.link.clone().map(|link| {
            div()
                .id(SharedString::from(format!("suggestion-link-{id}")))
                .text_xs()
                .text_color(cx.theme().link)
                .cursor_pointer()
                .child(suggestion_link_label(&link))
                .on_click(move |_, _, cx| cx.open_url(&link))
        });
        div()
            .debug_selector(move || format!("suggestion-{id}"))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(suggestion.title.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(suggestion.why.clone()),
            )
            .children(link)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        action("look-start", tr("Start"), true).on_click(cx.listener(
                            move |this, _, window, cx| this.start_suggestion(id, window, cx),
                        )),
                    )
                    .child(action("look-dismiss", tr("Dismiss"), false).on_click(
                        cx.listener(move |this, _, _, cx| this.dismiss_suggestion(id, cx)),
                    )),
            )
    }

    fn set_look(
        &mut self,
        change: impl FnOnce(&mut orcxide_core::LookSetting),
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let set = |look: &mut Look| {
            look.set(change, look_now());
            Ok(())
        };
        self.change_look(&folder, set, cx);
    }

    /// The group "Look around" of the settings.
    pub(super) fn look_group(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().px_2().text_xs().text_color(muted).child(text);
        let group = super::bot_settings::group(Some("Look around"), cx);
        if !looks_around(&bot.settings.agent) {
            return group.child(note(
                tr("Look around works with Claude and Codex.").to_owned(),
            ));
        }
        let setting = self
            .bots
            .looks
            .get(&bot.folder)
            .map_or_default(|look| look.setting.clone());
        let toggle = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .py_1()
                .cursor_pointer()
                .child(label)
                .child(switch(on, cx))
        };
        let on = setting.on;
        let weekdays = setting.weekdays_only;
        let group =
            group
                .child(toggle("look-on", tr("Look around"), on).on_click(
                    cx.listener(move |this, _, _, cx| this.set_look(|s| s.on = !on, cx)),
                ));
        if !on {
            return group;
        }
        let every = LookEvery::ALL.into_iter().enumerate().map(|(at, every)| {
            let chosen = setting.every == every;
            line(SharedString::from(format!("look-every-{at}")), cx)
                .debug_selector(move || format!("look-every-{at}"))
                .when(chosen, |line| line.bg(cx.theme().sidebar_accent))
                .child(tr(every.label()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_look(|s| s.every = every, cx)))
        });
        let last = self.bots.looks.get(&bot.folder).and_then(|look| {
            let run = look.runs.iter().rev().find(|run| run.ended.is_some())?;
            Timestamp::from_second(run.started).ok()
        });
        let last = last.map(|at| {
            let at = TimeZone::system().to_datetime(at);
            format!("{}: {}", tr("Last looked"), at.strftime("%F %R"))
        });
        group
            .child(note(tr("How often").to_owned()))
            .children(every)
            .child(
                toggle("look-weekdays", tr("Weekdays only"), weekdays).on_click(cx.listener(
                    move |this, _, _, cx| this.set_look(|s| s.weekdays_only = !weekdays, cx),
                )),
            )
            .child(note(tr("Look for").to_owned()))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .child(div().flex_1().child(Input::new(&page.look_focus)))
                    .child(
                        button("look-focus-save", tr("Save"), false, cx)
                            .debug_selector(|| "look-focus-save".to_owned())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let Some((_, page)) = this.page_here() else {
                                    return;
                                };
                                let focus = page.look_focus.read(cx).value().trim().to_owned();
                                this.set_look(|s| s.focus = focus, cx);
                            })),
                    ),
            )
            .children(last.map(note))
            .child(div().flex().px_2().child(self.look_now_button(cx)))
    }
}
