// Look around in the window follows Orca (https://github.com/stablyai/orca), commit 51bdb5677:
//   src/main/bots/look-around/bot-look-around-runner.ts
//   src/shared/bots/look-around/bot-look-around.ts (which agents can be held to reads)
//   src/renderer/src/components/bots/automations/BotUpNextSection.tsx (at commit 544803b9c3fb, as those below)
//   src/renderer/src/components/bots/automations/BotUpNextCount.tsx
//   src/renderer/src/components/bots/automations/bot-upcoming-copy.ts
//   src/renderer/src/components/bots/look-around/BotLookAroundRow.tsx
//   src/renderer/src/components/settings/bots/BotLookAroundSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Look around: a background run of the agent of a bot that only reads, the Suggestions it leaves, and its settings.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use orcxide_core::{
    AGENTS, Bot, CardKind, ChatNotes, CodexLook, HomeChat, LOOK_FAILURES_TO_TURN_OFF, Look,
    LookEnd, LookEvery, LookNews, LookStep, Suggestion, SuggestionSource, SuggestionStatus,
    find_command, look_now, model_arguments, run_claude_look, run_codex_look, session_file_of,
    suggestion_link_label, suggestion_source,
};

use super::Workbench;
use super::bot_automations::{BuiltIn, BuiltInRow, built_in_row, row_actions};
use super::bot_items::To;
use super::bot_page::{BotPage, PageView};
use super::dialog::button;
use super::settings::switch;
use super::side::Side;
use crate::dates;
use crate::i18n::{tr, trf};
use crate::launch::command_of;

/// The steps of a look that are shown; older ones scroll off.
const STEPS_SHOWN: usize = 8;
/// How long a look may take.
const LIMIT: Duration = Duration::from_mins(10);
/// Time lost by the clock of the run past this means the computer slept in it.
const SLEPT: Duration = Duration::from_secs(10);

/// The seconds after a look ended in which its record may still be written.
const SETTLES: i64 = 60;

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
        // The look is kept as a chat of the bot, where its last words and a usage limit are read.
        "--name",
        "Look around",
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

/// A time of the clock of this computer, written as `style` has it.
fn at_clock(at: i64, style: fn(DateTime) -> String) -> String {
    let Ok(at) = Timestamp::from_second(at) else {
        return String::new();
    };
    style(TimeZone::system().to_datetime(at))
}

/// The days from the day of `now` to that of `at`.
fn days_ahead(at: i64, now: i64) -> i32 {
    let day = |at| {
        let at = Timestamp::from_second(at).unwrap_or_default();
        TimeZone::system().to_datetime(at).date()
    };
    let span = day(now).until(day(at)).unwrap_or_default();
    span.get_days()
}

/// "4:12" today, "yesterday", then the date: when something was.
fn when_was(
    at: i64,
    now: i64,
    today: &'static str,
    yesterday: &'static str,
    earlier: &'static str,
) -> String {
    match days_ahead(at, now) {
        0 => trf(today, &[&at_clock(at, dates::time)]),
        -1 => trf(yesterday, &[&at_clock(at, dates::time)]),
        _ => trf(earlier, &[&at_clock(at, dates::day)]),
    }
}

/// The next run, short enough for the end of a row.
fn upcoming_short(at: i64, now: i64) -> String {
    let ahead = at - now;
    if ahead < 3600 {
        let minutes = ((ahead + 59) / 60).clamp(1, 59);
        return trf("in {}m", &[&minutes.to_string()]);
    }
    match days_ahead(at, now) {
        0 => at_clock(at, dates::time),
        1 => at_clock(at, dates::weekday_time),
        2..=6 => at_clock(at, dates::weekday),
        _ => at_clock(at, dates::day),
    }
}

/// "Today at 16:00", "Tomorrow at 9:00", then the day.
fn upcoming_at(at: i64, now: i64) -> String {
    match days_ahead(at, now) {
        0 => trf("Today at {}", &[&at_clock(at, dates::time)]),
        1 => trf("Tomorrow at {}", &[&at_clock(at, dates::time)]),
        2..=6 => at_clock(at, dates::weekday_time),
        _ => at_clock(at, dates::day_time),
    }
}

/// The schedule in words: "weekdays, 8:00 to 20:00, every 4 hours".
fn every_text(every: LookEvery, weekdays_only: bool) -> String {
    let hours = every.hours();
    let hour = |at: Option<&i8>| format!("{}:00", at.copied().unwrap_or_default());
    let (first, last) = (hour(hours.first()), hour(hours.last()));
    let said = match every {
        LookEvery::FourHours => trf("{} to {}, every 4 hours", &[&first, &last]),
        LookEvery::TwoHours => trf("{} to {}, every 2 hours", &[&first, &last]),
        LookEvery::TwiceDaily => trf("twice a day, {} and {}", &[&first, &last]),
        LookEvery::Mornings => trf("each morning at {}", &[&first]),
    };
    if weekdays_only {
        trf("weekdays, {}", &[&said])
    } else {
        said
    }
}

/// What runs a look to its end, telling of its steps.
type Runner = Box<dyn FnOnce(&mut dyn FnMut(LookStep), &mut Option<String>) -> LookEnd + Send>;

/// Add what `step` tells to the steps of a look.
fn take_step(steps: &mut Vec<LookStep>, step: LookStep) {
    if let Some(known) = steps.iter_mut().find(|known| known.id == step.id) {
        known.worked = step.worked;
    } else if !step.tool.is_empty() {
        steps.push(step);
        let excess = steps.len().saturating_sub(STEPS_SHOWN);
        steps.drain(..excess);
    }
}

/// A step in words, and its mark.
fn step_words(step: &LookStep) -> (String, IconName) {
    let running = step.worked.is_none();
    let target = step.target.as_str();
    let (words, icon) = match step.tool.as_str() {
        "Bash" => {
            let icon = if target.starts_with("gh ") {
                IconName::Github
            } else {
                IconName::SquareTerminal
            };
            (("Running command {}", "Ran command {}"), icon)
        }
        "Read" => (("Reading {}", "Read {}"), IconName::File),
        "Grep" | "Glob" => (("Searching {}", "Searched {}"), IconName::Search),
        other => return (format!("{other} {target}"), IconName::Wrench),
    };
    let words = if running { words.0 } else { words.1 };
    (trf(words, &[target]), icon)
}

/// The name of the agent as it is shown.
fn agent_name(id: &str) -> &str {
    let agent = AGENTS.iter().find(|agent| agent.id == id);
    agent.map_or(id, |agent| agent.name)
}

fn next_look(look: &Look, folder: &str) -> Option<i64> {
    let now = Timestamp::now().to_zoned_datetime(TimeZone::system());
    look.next_at(&now, folder)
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
        self.see_suggestions(cx);
        // What the bots do on their own is done once, by the main window.
        if !self.bots.enabled || self.is_secondary() {
            return;
        }
        if self.bots.looks_closed.is_none() && !self.bots.list.is_empty() {
            self.bots.looks_closed = Some(look_now());
            self.close_abandoned_looks(cx);
        }
        let now = Timestamp::now();
        let zoned = now.to_zoned_datetime(TimeZone::system());
        for bot in self.bots.list.clone() {
            if !looks_around(&bot.settings.agent) {
                continue;
            }
            let Some(mut look) = self.look_of(&bot.folder) else {
                continue;
            };
            if self.bots.looks.get(&bot.folder) != Some(&look) {
                self.bots.looks.insert(bot.folder.clone(), look.clone());
                cx.notify();
            }
            // Each bot has its own look, so one that runs does not hold back the others.
            let busy = self.bots.looking.contains(&bot.folder);
            if busy || bot.settings.paused || !look.setting.on {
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

    /// Mark the suggestions seen while they are shown; those new since the page was opened keep their dot.
    fn see_suggestions(&mut self, cx: &mut Context<Self>) {
        let shown = self.page_here().map(|(bot, _)| bot.folder.clone());
        let Some(folder) = shown.filter(|_| self.side == Some(Side::BotHome)) else {
            self.bots.seen = None;
            return;
        };
        self.read_look(&folder);
        let Some(look) = self.bots.looks.get(&folder) else {
            return;
        };
        if self.bots.seen.as_ref().is_none_or(|(of, _)| *of != folder) {
            self.bots.seen = Some((folder.clone(), look.seen_at.unwrap_or(0)));
        }
        if !look.folded && look.unseen(look_now()) > 0 {
            let seen = |look: &mut Look| {
                look.seen_at = Some(look_now());
                Ok(())
            };
            self.change_look(&folder, seen, cx);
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
        self.bots.heard.remove(&bot.folder);
        cx.notify();
        let folder = bot.folder;
        let (told, steps) = async_channel::unbounded();
        let of = folder.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = steps.recv().await {
                let taken = this.update(cx, |this, cx| {
                    take_step(this.bots.heard.entry(of.clone()).or_default(), step);
                    cx.notify();
                });
                if taken.is_err() {
                    break;
                }
            }
        })
        .detach();
        let work = cx.background_spawn(async move {
            // The clock of the run stands still while the computer sleeps, that of the wall does not.
            let (wall, awake) = (SystemTime::now(), Instant::now());
            let mut chat = None;
            let end = runner(&mut |step| drop(told.send_blocking(step)), &mut chat);
            let wall = wall.elapsed().unwrap_or_default();
            let slept = wall.saturating_sub(awake.elapsed()) > SLEPT;
            let end = if slept && end != LookEnd::Done {
                LookEnd::Asleep
            } else {
                end
            };
            (end, chat)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (end, chat) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.looked(&folder, &run, chat.as_deref(), end, window, cx);
            });
        })
        .detach();
    }

    /// Keep how the look ended and tell the owner of a failure that is news.
    fn looked(
        &mut self,
        folder: &str,
        run: &str,
        chat: Option<&str>,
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
        let ended = |look: &mut Look| {
            if let Some(chat) = chat {
                look.kept_as(run, chat);
            }
            Ok(look.end(run, look_now(), end))
        };
        let news = self.change_look(folder, ended, cx);
        self.close_superseded_looks(&bot, cx);
        let Some(Some(news)) = news else {
            return;
        };
        if news == LookNews::TurnedOff {
            let count = LOOK_FAILURES_TO_TURN_OFF;
            self.note_in_home_chat(&bot.home, CardKind::LookOff { count }, cx);
        }
        let body = match news {
            LookNews::Failed => end.error().map_or_default(said),
            LookNews::TurnedOff => trf(
                "Look around turned off: the last {} looks failed. Turn it back on in Settings.",
                &[&LOOK_FAILURES_TO_TURN_OFF.to_string()],
            ),
        };
        self.tell_owner(&bot, bot.name.clone(), body, window, cx);
    }

    /// Take the chats of the looks that a later one superseded off the list, as Orca does
    /// (`bot-superseded-look-close.ts`). One that is open, or was written to since its look ended, stays.
    pub(super) fn close_superseded_looks(&mut self, bot: &Bot, cx: &mut Context<Self>) {
        let Some(look) = self.look_of(&bot.folder) else {
            return;
        };
        let roots: Vec<_> = self.distinct_history().into_iter().map(|r| r.1).collect();
        for (run, chat, ended) in look.superseded() {
            let file = roots
                .iter()
                .find_map(|roots| session_file_of(roots, &bot.settings.agent, &chat));
            // Without its record there is no telling whether somebody went on in it.
            let written = file.and_then(|file| fs::metadata(file).ok()?.modified().ok());
            let untouched = written.is_some_and(|at| {
                let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
                i64::try_from(at.as_secs()).unwrap_or(i64::MAX) <= ended + SETTLES
            });
            let open = self.tab_of_chat(&chat);
            let used = self.bots.groups.iter().any(|g| g.uses_session(&chat));
            if !untouched || open || used {
                continue;
            }
            match ChatNotes::close(&bot.home, &chat) {
                Ok(()) => {
                    let closed = |look: &mut Look| {
                        look.closed(&run);
                        Ok(())
                    };
                    self.change_look(&bot.folder, closed, cx);
                }
                Err(error) => eprintln!("orcxide: chats.toml: {error}"),
            }
        }
    }

    /// What runs the look to its end, or nothing when its agent cannot be started.
    fn look_runner(&self, bot: &Bot, run: &str, prompt: String) -> Option<Runner> {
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
            Some(Box::new(move |step, chat| {
                run_codex_look(command, &look, LIMIT, step, chat)
            }))
        } else {
            command.args(arguments(bot, &preamble, &orcxide));
            Some(Box::new(move |step, chat| {
                run_claude_look(command, prompt, LIMIT, step, chat)
            }))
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
            let folder = bot.folder.clone();
            self.start_look(bot, window, cx);
            if !self.bots.looking.contains(&folder)
                && let Some(page) = self.page_mut()
            {
                page.problem = Some(tr("Could not start a look. Try again.").to_owned());
            }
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
        let To::Pane(view) = self.home_chat_of(&bot, cx) else {
            return;
        };
        let words = unsent.words.clone();
        let holds = |(_, pane): &(&super::Id, &super::Pane)| pane.view == view;
        let held = self.panes.iter().find(holds).map(|(&id, _)| id);
        if let Some(chat) = held.and_then(|id| self.chat_mut(id)) {
            chat.composer.draft(&words, window, cx);
        } else if !view.read(cx).paste_to(&self.reader(None), &words) {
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

    /// The number of new suggestions, on the row of the bot; a folded section counts none.
    pub(super) fn new_suggestions(
        &self,
        folder: &str,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let look = self.bots.looks.get(folder).filter(|look| !look.folded)?;
        let count = look.unseen(look_now());
        let said = if count == 1 {
            "{} new suggestion"
        } else {
            "{} new suggestions"
        };
        let said = SharedString::from(trf(said, &[&count.to_string()]));
        let selector = format!("new-suggestions-{folder}");
        (count > 0).then(|| {
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex_none()
                .flex()
                .items_center()
                .gap_0p5()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::Lightbulb).size_3())
                .child(count.to_string())
                .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
        })
    }

    /// The header's Look now: a spinner while looking, else a refresh that shows on hover.
    fn header_look_button(look: &Look, looking: bool, cx: &Context<Self>) -> AnyElement {
        if looking {
            return div()
                .id("looking")
                .debug_selector(|| "looking".to_owned())
                .cursor_pointer()
                .child(Spinner::new().xsmall())
                .tooltip(|window, cx| Tooltip::new(tr("Looking around")).build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_steps(cx);
                }))
                .into_any_element();
        }
        let ended = look.runs.iter().rev().find_map(|run| run.ended);
        let said = ended.map(|at| {
            let (today, yesterday) = ("Looked {}", "Looked yesterday {}");
            when_was(at, look_now(), today, yesterday, today)
        });
        let tip = SharedString::from(said.map_or_else(
            || tr("Look now").to_owned(),
            |said| format!("{}\n{said}", tr("Look now")),
        ));
        Button::new("look-now")
            .debug_selector(|| "look-now".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::RefreshCw)
            .tooltip(tip)
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.look_at_once(window, cx);
            }))
            .into_any_element()
    }

    /// "Suggestions" on the page of the bot, while it has some or is looking.
    pub(super) fn suggestions_section(&self, bot: &Bot, cx: &Context<Self>) -> Option<Div> {
        let look = self.bots.looks.get(&bot.folder)?;
        let found = look.open(look_now());
        let looking = self.bots.looking.contains(&bot.folder);
        if found.is_empty() && !looking {
            return None;
        }
        let open = !look.folded;
        let seen = self.bots.seen.as_ref();
        let seen = seen.filter(|(of, _)| *of == bot.folder);
        let seen = seen.map_or_else(|| look.seen_at.unwrap_or(0), |(_, at)| *at);
        let fresh = found.iter().filter(|s| s.at > seen).count();
        let muted = cx.theme().muted_foreground;
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let summary = (!open).then(|| {
            div()
                .flex()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .child(found.len().to_string())
                .children((fresh > 0).then(|| {
                    let said = trf("{} new", &[&fresh.to_string()]);
                    div()
                        .text_color(cx.theme().foreground)
                        .child(format!("· {said}"))
                }))
        });
        let button = div()
            .when(!looking, |button| {
                button
                    .invisible()
                    .group_hover("suggestions-head", Styled::visible)
            })
            .child(Self::header_look_button(look, looking, cx));
        let folder = bot.folder.clone();
        let head = div()
            .id("suggestions-head")
            .debug_selector(|| "suggestions-head".to_owned())
            .group("suggestions-head")
            .h_7()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(tr("Suggestions")),
            )
            .children(summary)
            .child(Icon::new(chevron).size_3().text_color(muted))
            .child(div().flex_1())
            .child(button)
            .on_click(cx.listener(move |this, _, _, cx| {
                let fold = |look: &mut Look| {
                    look.folded = open;
                    Ok(())
                };
                this.change_look(&folder, fold, cx);
            }));
        let steps = (open && looking && self.bots.steps_of.as_deref() == Some(&bot.folder))
            .then(|| self.look_steps(&bot.folder, cx))
            .flatten();
        let rows = open.then(|| {
            found
                .into_iter()
                .map(|s| Self::suggestion_row(s, s.at > seen, cx))
                .collect::<Vec<_>>()
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(head)
                .children(steps)
                .children(rows.into_iter().flatten()),
        )
    }

    /// Show or hide the steps of the running look; showing them unfolds the section.
    fn toggle_steps(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let closed = self.bots.looks.get(&folder).is_some_and(|look| look.folded);
        let shown = !closed && self.bots.steps_of.as_deref() == Some(&folder);
        self.bots.steps_of = (!shown).then(|| folder.clone());
        if closed {
            let unfold = |look: &mut Look| {
                look.folded = false;
                Ok(())
            };
            self.change_look(&folder, unfold, cx);
        }
        cx.notify();
    }

    /// The latest steps of the running look.
    fn look_steps(&self, folder: &str, cx: &Context<Self>) -> Option<Div> {
        let steps = self.bots.heard.get(folder).filter(|s| !s.is_empty())?;
        let theme = cx.theme();
        let (muted, text) = (theme.muted_foreground, theme.foreground);
        let rows = steps.iter().map(|step| {
            let (words, icon) = step_words(step);
            let end = match step.worked {
                None => Spinner::new().xsmall().into_any_element(),
                Some(true) => Icon::new(IconName::Check).size_3().into_any_element(),
                Some(false) => Icon::new(IconName::Close).size_3().into_any_element(),
            };
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(if step.worked.is_none() { text } else { muted })
                .child(Icon::new(icon).size_3p5())
                .child(div().flex_1().min_w_0().truncate().child(words))
                .child(end)
        });
        Some(
            div()
                .debug_selector(|| "look-steps".to_owned())
                .mx_2()
                .mb_1p5()
                .pl_2p5()
                .py_0p5()
                .border_l_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .gap_1()
                .children(rows),
        )
    }

    fn suggestion_row(suggestion: &Suggestion, fresh: bool, cx: &Context<Self>) -> AnyElement {
        let id = suggestion.id;
        let muted = cx.theme().muted_foreground;
        let over = cx.theme().sidebar_accent;
        let group = SharedString::from(format!("suggestion-{id}"));
        let link = suggestion.link.clone();
        let label = link.as_deref().map(suggestion_link_label);
        // The mark of a source there is no picture of stays empty, so that every title starts at one edge.
        let github = link.as_deref().and_then(suggestion_source) == Some(SuggestionSource::GitHub);
        let source = div()
            .flex_none()
            .w_4()
            .h_5()
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .children(github.then(|| Icon::new(IconName::Github).size_3p5()));
        let said = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_size(px(13.))
                    .child(suggestion.title.clone()),
            )
            .children(label.clone().map(|label| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .child(div().truncate().child(label))
                    .child(Icon::new(IconName::ArrowUpRight).size_3())
            }));
        let actions = Self::suggestion_actions(id, group.clone(), cx);
        let row = div()
            .id(("suggestion", id))
            .debug_selector(move || format!("suggestion-{id}"))
            .group(group)
            .relative()
            .flex()
            .items_start()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .hover(move |row| row.bg(over))
            .child(source)
            .child(said)
            .children(fresh.then(|| {
                div()
                    .flex_none()
                    .mt_2()
                    .size_1p5()
                    .rounded_full()
                    .bg(cx.theme().foreground)
            }))
            .child(actions)
            .when_some(link, |row, link| {
                row.cursor_pointer()
                    .on_click(move |_, _, cx| cx.open_url(&link))
            });
        Self::suggestion_card(suggestion, label, row)
    }

    /// Start and Dismiss, over the end of the row while it is pointed at.
    fn suggestion_actions(id: u64, group: SharedString, cx: &Context<Self>) -> Div {
        let start = button(
            SharedString::from(format!("look-start-{id}")),
            tr("Start"),
            false,
            cx,
        )
        .debug_selector(move || format!("look-start-{id}"))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.start_suggestion(id, window, cx);
        }));
        let dismiss = Button::new(SharedString::from(format!("look-dismiss-{id}")))
            .debug_selector(move || format!("look-dismiss-{id}"))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(tr("Dismiss"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.dismiss_suggestion(id, cx);
            }));
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .flex()
            .items_center()
            .gap_1()
            .pl_1()
            .pr_1p5()
            .rounded_r_sm()
            .bg(cx.theme().sidebar_accent)
            .invisible()
            .group_hover(group, Styled::visible)
            .child(start)
            .child(dismiss)
    }

    /// `row`, with the card that shows over it: the title, why, and where the link leads.
    fn suggestion_card(
        suggestion: &Suggestion,
        label: Option<String>,
        row: impl IntoElement + 'static,
    ) -> AnyElement {
        let (title, why) = (suggestion.title.clone(), suggestion.why.clone());
        HoverCard::new(("suggestion-card", suggestion.id))
            .trigger_style(StyleRefinement::default().w_full().flex_none())
            .trigger(row)
            .content(move |_, _, cx| {
                let muted = cx.theme().muted_foreground;
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .w(px(280.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title.clone()))
                    .child(div().text_color(muted).child(why.clone()))
                    .children(
                        label
                            .clone()
                            .map(|label| div().text_color(muted).child(label)),
                    )
            })
            .into_any_element()
    }

    /// "Look around" among the automations of the bot.
    pub(super) fn look_row(&self, bot: &Bot, cx: &Context<Self>) -> Option<BuiltIn> {
        if !looks_around(&bot.settings.agent) {
            return None;
        }
        let look = self.bots.looks.get(&bot.folder);
        let look = look.cloned().unwrap_or_default();
        let on = look.setting.on;
        let looking = self.bots.looking.contains(&bot.folder);
        let now = look_now();
        let zoned = Timestamp::now().to_zoned_datetime(TimeZone::system());
        // Its time has come and the look has not started yet.
        let due = !looking && !bot.settings.paused && look.due(&zoned, &bot.folder).is_some();
        let last = look.runs.iter().rev().find(|run| run.ended.is_some());
        let (word, why, mark) = Self::look_state(bot, &look, looking, cx);
        // Due or looking, there is no time of the next one to say.
        let next = next_look(&look, &bot.folder).filter(|_| on && !looking && !due);
        let rank = match word {
            Some("Failed" | "Stopped") => (0, i64::MAX),
            Some("Looking around") => (1, i64::MAX),
            Some("Paused") => (4, i64::MAX),
            _ if due => (2, now),
            _ => next.map_or((3, i64::MAX), |next| (2, next)),
        };
        let word = if due { Some("Due now") } else { word };
        let word = word.map(|word| tr(word).to_owned());
        let every = every_text(look.setting.every, look.setting.weekdays_only);
        let mut facts = vec![match next {
            Some(at) => trf("Next {} · {}", &[&upcoming_at(at, now), &every]),
            None if last.is_some() || !on => trf("Runs {}", &[&every]),
            None => trf("After your first chat · then {}", &[&every]),
        }];
        if let Some(at) = last.and_then(|run| run.ended) {
            facts.push(when_was(at, now, "Ran {}", "Ran yesterday", "Ran {}"));
        }
        let element = built_in_row(
            BuiltInRow {
                id: "look-row",
                name: tr("Look around"),
                mark,
                on,
                next: next.map(|at| upcoming_short(at, now)),
                actions: Self::look_row_actions(on, looking, cx),
                said: word.map(|word| match why {
                    Some(why) => format!("{word} · {why}"),
                    None => word,
                }),
                facts,
            },
            cx.listener(|this, _, window, cx| this.show_page(PageView::Settings, window, cx)),
            cx,
        );
        Some(BuiltIn { rank, element })
    }

    /// What the row of Look around is in: the word for it, why, and its mark.
    fn look_state(
        bot: &Bot,
        look: &Look,
        looking: bool,
        cx: &Context<Self>,
    ) -> (Option<&'static str>, Option<String>, AnyElement) {
        let theme = cx.theme();
        let icon = |name: IconName, color: Hsla| {
            let icon = Icon::new(name).size_3p5().text_color(color);
            icon.into_any_element()
        };
        let last = look.runs.iter().rev().find(|run| run.ended.is_some());
        if !look.setting.on {
            let mark = icon(IconName::Pause, theme.muted_foreground);
            return (Some("Paused"), None, mark);
        }
        if looking {
            let mark = Spinner::new().xsmall().into_any_element();
            return (Some("Looking around"), None, mark);
        }
        if let Some(limit) = last.and_then(|run| run.limited) {
            let agent = agent_name(&bot.settings.agent);
            let now = look_now();
            let why = limit.resets.filter(|&at| at > now).map_or_else(
                || trf("{} hit its usage limit.", &[agent]),
                |at| {
                    let at = upcoming_at(at, now);
                    trf("{} hit its usage limit · resets {}", &[agent, &at])
                },
            );
            let mark = icon(IconName::CircleAlert, theme.warning);
            return (Some("Stopped"), Some(why), mark);
        }
        if let Some(why) = last.and_then(|run| run.error.as_deref()) {
            let mark = icon(IconName::CircleX, theme.danger);
            return (Some("Failed"), Some(said(why)), mark);
        }
        (None, None, icon(IconName::Eye, theme.muted_foreground))
    }

    /// Look now or Resume, and the menu of the row of Look around.
    fn look_row_actions(on: bool, looking: bool, cx: &Context<Self>) -> Div {
        let action = if on {
            Button::new("row-look-now")
                .debug_selector(|| "row-look-now".to_owned())
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .tooltip(tr("Look now"))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.look_at_once(window, cx);
                }))
        } else {
            Button::new("row-look-resume")
                .debug_selector(|| "row-look-resume".to_owned())
                .ghost()
                .xsmall()
                .icon(IconName::CirclePlay)
                .tooltip(tr("Resume"))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_look(|s| s.on = true, cx);
                }))
        };
        let workbench = cx.weak_entity();
        let menu = Button::new("row-look-menu")
            .debug_selector(|| "row-look-menu".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .dropdown_menu(move |menu, _, _| {
                let item =
                    |label: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                        let workbench = workbench.clone();
                        PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| run(this, window, cx));
                        })
                    };
                let menu = if on {
                    let now = item("Look now", |this, window, cx| {
                        this.look_at_once(window, cx);
                    });
                    menu.item(now.disabled(looking))
                        .item(item("Pause", |this, _, cx| {
                            this.set_look(|s| s.on = false, cx);
                        }))
                } else {
                    menu.item(item("Resume", |this, _, cx| {
                        this.set_look(|s| s.on = true, cx);
                    }))
                };
                menu.separator()
                    .item(item("Look around settings", |this, window, cx| {
                        this.show_page(PageView::Settings, window, cx);
                    }))
            });
        row_actions("look-row", action, menu, cx)
    }

    /// Keep what Look for says.
    pub(super) fn save_look_focus(&mut self, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let focus = page.look_focus.read(cx).value().trim().to_owned();
        let kept = self.bots.looks.get(&bot.folder);
        if kept.is_none_or(|look| look.setting.focus != focus) {
            self.set_look(|s| s.focus = focus, cx);
        }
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

    /// "Today 12:04 · took 3 min · 4 suggestions", or when the first look comes.
    fn last_looked(look: &Look, folder: &str) -> String {
        let last = look.runs.iter().rev().find(|run| run.ended.is_some());
        let Some(run) = last else {
            let none = "The first look comes a few hours after your first conversation.";
            return next_look(look, folder).map_or_else(
                || tr(none).to_owned(),
                |at| trf("First look: {}", &[&upcoming_at(at, look_now())]),
            );
        };
        let ended = run.ended.unwrap_or(run.started);
        let minutes = ((ended - run.started + 30) / 60).max(1);
        let count = look.open(look_now()).len();
        let suggestions = if count == 1 {
            "{} suggestion"
        } else {
            "{} suggestions"
        };
        [
            at_clock(ended, dates::day_time),
            trf("took {} min", &[&minutes.to_string()]),
            trf(suggestions, &[&count.to_string()]),
        ]
        .join(" · ")
    }

    /// What the settings say of the last look, with Look now.
    fn last_look(&self, bot: &Bot, look: &Look, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().px_2().text_xs().text_color(muted).child(text);
        let failed = look.runs.iter().rev().find(|run| run.ended.is_some());
        let failed = failed.and_then(|run| run.error.as_deref()).map(|why| {
            div()
                .px_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(said(why))
        });
        let off = look.turned_off.then(|| {
            let count = LOOK_FAILURES_TO_TURN_OFF.to_string();
            let off =
                "Look around turned off: the last {} looks failed. Turn it back on in Settings.";
            note(trf(off, &[&count]))
        });
        let label = if self.bots.looking.contains(&bot.folder) {
            tr("Looking…")
        } else {
            tr("Look now")
        };
        let look_now_button = button("look-now-settings", label, false, cx)
            .debug_selector(|| "look-now-settings".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.look_at_once(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(off)
            .child(note(tr("Last looked").to_owned()))
            .child(note(Self::last_looked(look, &bot.folder)))
            .children(failed)
            .child(note(
                tr("orcxide must be running on this computer.").to_owned(),
            ))
            .child(div().flex().px_2().child(look_now_button))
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
        let look = self
            .bots
            .looks
            .get(&bot.folder)
            .cloned()
            .unwrap_or_default();
        let setting = look.setting.clone();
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
        let mut said = tr(setting.every.label()).to_owned();
        if let Some(at) = look.runs.iter().rev().find_map(|run| run.ended) {
            said = trf(
                "{} · last looked {}",
                &[&said, &at_clock(at, dates::day_time)],
            );
        }
        let group = group
            .child(
                toggle("look-on", tr("Look around"), on)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_look(|s| s.on = !on, cx))),
            )
            .child(note(said));
        if !on {
            let does =
                "Read connected apps and projects to suggest next steps. No posts or file changes.";
            return group.child(note(tr(does).to_owned()));
        }
        let every = LookEvery::ALL.into_iter().enumerate().map(|(at, every)| {
            let chosen = setting.every == every;
            line(SharedString::from(format!("look-every-{at}")), cx)
                .debug_selector(move || format!("look-every-{at}"))
                .when(chosen, |line| line.bg(cx.theme().sidebar_accent))
                .child(tr(every.label()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_look(|s| s.every = every, cx)))
        });
        let agent = agent_name(&bot.settings.agent);
        group
            .child(note(tr("How often").to_owned()))
            .child(note(trf(
                "Each look uses your {} plan, like a short chat.",
                &[agent],
            )))
            .children(every)
            .child(
                toggle("look-weekdays", tr("Weekdays only"), weekdays).on_click(cx.listener(
                    move |this, _, _, cx| this.set_look(|s| s.weekdays_only = !weekdays, cx),
                )),
            )
            .child(note(tr("Look for").to_owned()))
            .child(div().px_2().child(Input::new(&page.look_focus)))
            .child(note(
                tr("Optional. Leave empty to look for anything waiting on you.").to_owned(),
            ))
            .child(self.last_look(bot, &look, cx))
    }
}
