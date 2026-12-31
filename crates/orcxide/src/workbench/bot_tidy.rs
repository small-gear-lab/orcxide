// The nightly tidy-up in the window follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/bots/bot-memory-tidy-up-runner.ts
//   src/main/bots/bot-memory-tidy-up-runtime.ts
//   src/renderer/src/components/settings/bots/BotTidyUpSection.tsx
//   src/renderer/src/components/settings/bots/BotTidyUpReview.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Running the tidy-up of a bot's memory, one at a time, while the window lives, and its page in the settings.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    Bot, CardKind, GITHUB_ASKED, Roots, TIDY_CHATS, TIDY_FIRST_LOOKBACK, Tidy, TidyChat, TidyEvery,
    TidySummary, conversation, find_command, model_arguments, read_memory, session_cache,
    session_file_of, sessions_where, tidy_apply, tidy_offset, tidy_prompt,
};

use super::Workbench;
use super::bot_automations::{BuiltIn, BuiltInRow, built_in_row, row_actions};
use super::bot_page::{BotPage, PageView};
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::switch;
use crate::i18n::{tr, trf};

/// How long a run may take.
const LIMIT: Duration = Duration::from_mins(10);
/// How often the clock is looked at, in seconds of the window's tick.
pub(super) const TIDY_EVERY_TICKS: u32 = 30;

/// The command that asks the agent of `bot` once, with no tools where it can be told so; none for other agents.
fn command(bot: &Bot) -> Option<Vec<String>> {
    let words: &[&str] = match bot.settings.agent.as_str() {
        "claude" => &[
            "claude",
            "-p",
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
        ],
        "codex" => &[
            "codex",
            "exec",
            "--sandbox",
            "read-only",
            "--ephemeral",
            "--skip-git-repo-check",
        ],
        _ => return None,
    };
    let mut command: Vec<String> = words.iter().map(|&word| word.to_owned()).collect();
    if let Some(model) = &bot.settings.model {
        command.extend(model_arguments(&bot.settings.agent, model));
    }
    Some(command)
}

/// Run the command with `prompt` as its input and give back how it ended and what it wrote; nothing when it took
/// longer than `limit` and was stopped.
pub(super) fn run_to_end(
    mut command: Command,
    prompt: String,
    limit: Duration,
) -> std::io::Result<Option<(ExitStatus, String)>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    // Each on its own, so that neither side waits for the other and the limit holds.
    std::thread::spawn(move || {
        stdin.map(|mut stdin| stdin.write_all(prompt.as_bytes()));
    });
    let reader = std::thread::spawn(move || {
        let mut said = String::new();
        stdout.map(|mut stdout| stdout.read_to_string(&mut said));
        said
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > limit {
            drop(child.kill());
            drop(child.wait());
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok(Some((status, reader.join().unwrap_or_default())))
}

/// Hand the prompt to the program and give back what it wrote, or stop it after `limit`.
fn ask(
    program: &Path,
    arguments: &[String],
    directory: &Path,
    prompt: String,
    limit: Duration,
) -> Result<String, String> {
    let failed = |_: std::io::Error| "The last tidy-up couldn't start.".to_owned();
    std::fs::create_dir_all(directory).map_err(failed)?;
    let mut command = Command::new(program);
    command.args(arguments).current_dir(directory);
    let Some((status, said)) = run_to_end(command, prompt, limit).map_err(failed)? else {
        return Err("The last tidy-up was stopped after 10 min.".to_owned());
    };
    if status.success() && !said.trim().is_empty() {
        Ok(said)
    } else {
        Err("The last tidy-up didn't finish.".to_owned())
    }
}

/// Whether orcxide or an automation typed this, and not the owner.
fn scripted(text: &str, automations: &[String]) -> bool {
    text.contains(GITHUB_ASKED)
        || (text.contains(".groups/") && text.contains("answer in the group chat"))
        || text.starts_with("You are responding in the shared group ")
        || automations
            .iter()
            .any(|prompt| !prompt.is_empty() && text.contains(prompt.as_str()))
}

/// The owner's lines and the bot's replies to them, in the chats of `home` that changed since `since`.
fn chats_since(
    places: Vec<(Option<String>, Roots)>,
    home: &Path,
    since: i64,
    automations: &[String],
) -> Vec<TidyChat> {
    let since = u64::try_from(since).unwrap_or(0);
    let mut found = Vec::new();
    for (_, roots) in places {
        let in_home = |session: &orcxide_core::Session| {
            session.directory.as_deref() == Some(home) && session.modified >= since
        };
        for session in sessions_where(&roots, TIDY_CHATS, session_cache().as_deref(), in_home) {
            found.push((roots.clone(), session));
        }
    }
    found.sort_by_key(|(_, session)| std::cmp::Reverse(session.modified));
    let chats = found.into_iter().filter_map(|(roots, session)| {
        let file = session_file_of(&roots, session.agent, &session.id)?;
        let mut owners = false;
        let lines: Vec<(bool, String)> = conversation(session.agent, &file)
            .into_iter()
            .filter(|message| !message.tool)
            .filter_map(|message| {
                if message.from_user {
                    owners = !scripted(&message.text, automations);
                }
                owners.then_some((message.from_user, message.text))
            })
            .collect();
        let title = Some(session.title).filter(|title| !title.is_empty());
        (!lines.is_empty()).then_some(TidyChat { title, lines })
    });
    chats.take(TIDY_CHATS).collect()
}

/// A run that is about to start.
struct Run {
    bot: Bot,
    program: PathBuf,
    arguments: Vec<String>,
    started: i64,
    since: i64,
    /// Asked for by hand: it runs without new chats.
    now: bool,
}

fn today() -> String {
    let now = TimeZone::system().to_datetime(Timestamp::now());
    now.strftime("%Y-%m-%d").to_string()
}

impl Workbench {
    fn tidy_of(&self, folder: &str) -> Option<Tidy> {
        let store = self.bots.shown()?;
        match store.tidies().get(folder) {
            Ok(tidy) => Some(tidy),
            Err(error) => {
                eprintln!("orcxide: the tidy-up of {folder}: {error}");
                None
            }
        }
    }

    fn change_tidy(&mut self, folder: &str, act: impl FnOnce(&mut Tidy), cx: &mut Context<Self>) {
        let Some(store) = self.bots.shown() else {
            return;
        };
        match store.tidies().change(folder, act) {
            Ok(tidy) => {
                self.bots.tidies.insert(folder.to_owned(), tidy);
            }
            Err(error) => eprintln!("orcxide: the tidy-up of {folder}: {error}"),
        }
        cx.notify();
    }

    /// Read again what the page of the bot says about its tidy-up.
    pub(super) fn read_tidy(&mut self, bot: &Bot) {
        if let Some(tidy) = self.tidy_of(&bot.folder) {
            self.bots.tidies.insert(bot.folder.clone(), tidy);
        }
    }

    fn tidy_program(&self, bot: &Bot) -> Option<(PathBuf, Vec<String>)> {
        let mut words = command(bot)?;
        let arguments = words.split_off(1);
        let search = self.agent_path.clone().or_else(|| std::env::var_os("PATH"));
        let program = find_command(&words[0], &search.unwrap_or_default())?;
        Some((program, arguments))
    }

    fn chat_is_working(&self, home: &PathBuf) -> bool {
        self.agent_status(home) == Some(super::Status::Working)
    }

    /// Start the tidy-up of the first bot that is owed one, when none runs.
    pub(super) fn follow_tidies(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.bots.tidying.is_some() || !self.bots.enabled {
            return;
        }
        let now = Timestamp::now();
        let zoned = now.to_zoned_datetime(TimeZone::system());
        let owed = self.bots.list.iter().find(|bot| {
            let Some(store) = self.bots.shown() else {
                return false;
            };
            let made = store.created(&bot.folder).unwrap_or(0) / 1_000_000_000;
            let made = i64::try_from(made).unwrap_or(0);
            !bot.settings.paused
                && command(bot).is_some()
                && self
                    .tidy_of(&bot.folder)
                    .is_some_and(|tidy| tidy.due(&zoned, made, tidy_offset(&bot.folder)))
                && !self.chat_is_working(&bot.home)
        });
        if let Some(bot) = owed.cloned() {
            self.start_tidy(bot, false, window, cx);
        }
    }

    fn start_tidy(&mut self, bot: Bot, now: bool, window: &Window, cx: &mut Context<Self>) {
        let started = Timestamp::now().as_second();
        let since = self
            .tidy_of(&bot.folder)
            .and_then(|tidy| tidy.through)
            .unwrap_or(started - TIDY_FIRST_LOOKBACK);
        let Some((program, arguments)) = self.tidy_program(&bot) else {
            let why = "The last tidy-up couldn't start.";
            self.tidy_failed(&bot, why, started, cx);
            return;
        };
        self.bots.tidying = Some(bot.folder.clone());
        let run = Run {
            bot,
            program,
            arguments,
            started,
            since,
            now,
        };
        self.run_tidy(run, window, cx);
    }

    fn run_tidy(&self, run: Run, window: &Window, cx: &mut Context<Self>) {
        let places = self.distinct_history();
        let automations: Vec<String> = self
            .bots
            .automations
            .as_ref()
            .and_then(|store| store.automations().ok())
            .map_or_default(|all| {
                all.into_iter()
                    .filter(|automation| automation.directory == run.bot.home)
                    .map(|automation| automation.prompt)
                    .collect()
            });
        let scratch = self
            .status_directory
            .clone()
            .unwrap_or_else(std::env::temp_dir)
            .join("tidy-up");
        let folder = run.bot.folder.clone();
        cx.notify();
        let work = cx.background_spawn(async move {
            let chats = chats_since(places, &run.bot.home, run.since, &automations);
            if chats.is_empty() && !run.now {
                return (run, 0, None);
            }
            let asked = read_memory(&run.bot.home)
                .map_err(|_| "The last tidy-up couldn't start.".to_owned())
                .and_then(|memory| {
                    let prompt = tidy_prompt(&run.bot.home, &memory, &chats, &today());
                    let reply = ask(&run.program, &run.arguments, &scratch, prompt, LIMIT)?;
                    Ok((memory, reply))
                });
            (run, chats.len(), Some(asked))
        });
        cx.spawn_in(window, async move |this, cx| {
            let (run, chats, asked) = work.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.finish_tidy(&folder, &run, chats, asked, cx);
            });
        })
        .detach();
    }

    fn finish_tidy(
        &mut self,
        folder: &str,
        run: &Run,
        chats: usize,
        asked: Option<Result<(String, String), String>>,
        cx: &mut Context<Self>,
    ) {
        self.bots.tidying = None;
        let now = Timestamp::now();
        let Some(store) = self.bots.shown() else {
            return;
        };
        // Deleted while it ran: nothing is written to what is left of it.
        if store.get(folder).is_err() {
            return;
        }
        let done = asked.map_or(Ok(None), |asked| {
            let (memory, reply) = asked?;
            let history = store.memory_history(folder);
            tidy_apply(&run.bot.home, &history, &memory, &reply, now, &today())
        });
        let second = now.as_second();
        match done {
            Ok(summary) => {
                let summary = summary.map(|summary| TidySummary {
                    at: second,
                    took: second - run.started,
                    chats,
                    ..summary
                });
                let wrote = summary.is_some();
                self.change_tidy(folder, |t| t.done(run.started, second, summary), cx);
                if wrote {
                    if let Some(store) = self.bots.shown() {
                        drop(store.refresh_preamble(&run.bot));
                    }
                    self.read_bot_page(cx);
                }
            }
            Err(why) => self.tidy_failed(&run.bot, &why, second, cx),
        }
    }

    /// Keep why a tidy-up did not do its work, and say so in the Home Chat when that turned it off.
    fn tidy_failed(&mut self, bot: &Bot, why: &str, at: i64, cx: &mut Context<Self>) {
        let mut turned_off = None;
        let failed = |tidy: &mut Tidy| {
            let was_on = tidy.on;
            tidy.failed(why, at);
            turned_off = (was_on && !tidy.on).then_some(tidy.failures);
        };
        self.change_tidy(&bot.folder, failed, cx);
        if let Some(count) = turned_off {
            let error = why.to_owned();
            let off = CardKind::TidyOff { count, error };
            self.note_in_home_chat(&bot.home, off, cx);
        }
    }

    /// "Tidy now".
    fn tidy_now(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let refusal = if self.bots.tidying.is_some() {
            Some("Already tidying.")
        } else if bot.settings.paused {
            Some("Turn the bot on to tidy its memory.")
        } else if self.chat_is_working(&bot.home) {
            Some("A chat is still working. Try again when it’s done.")
        } else {
            None
        };
        if let Some(page) = self.page_mut() {
            page.problem = refusal.map(|why| tr(why).to_owned());
        }
        if refusal.is_none() {
            self.start_tidy(bot, true, window, cx);
        }
        cx.notify();
    }

    fn ask_tidy_undo(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let bot = bot.clone();
        let change = page.history.as_ref().ok();
        let change = change.and_then(|changes| changes.iter().find(|c| c.id == id).cloned());
        let Some(change) = change else {
            return;
        };
        let lines = vec![
            Line::Text(tr("MEMORY.md goes back as it was.").to_owned()),
            Line::Text(tr("Copies in topic files and the archive stay.").to_owned()),
        ];
        let title = tr("Undo the tidy-up?").to_owned();
        let undo = Choice::new("undo-tidy", "Undo", true, move |this, _, cx| {
            if this.undo_in_memory(&bot, change.clone(), cx) {
                let undone = |tidy: &mut Tidy| {
                    if let Some(last) = &mut tidy.last {
                        last.undone = true;
                    }
                };
                this.change_tidy(&bot.folder, undone, cx);
            }
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![undo], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// "Tidy memory" among the automations of the bot, where its agent can be tidied.
    pub(super) fn tidy_row(&self, bot: &Bot, cx: &Context<Self>) -> Option<BuiltIn> {
        command(bot)?;
        let tidy = self.bots.tidies.get(&bot.folder);
        let tidy = tidy.cloned().unwrap_or_default();
        let on = tidy.on;
        let now = Timestamp::now().to_zoned_datetime(TimeZone::system());
        let rank = if on {
            tidy.next_night(&now)
                .map_or((3, i64::MAX), |next| (2, next))
        } else {
            (4, i64::MAX)
        };
        let after = match tidy.every {
            TidyEvery::Night => "Every day after {}",
            TidyEvery::Week => "Every 7 days after {}",
        };
        let folder = bot.folder.clone();
        let element = built_in_row(
            BuiltInRow {
                id: "tidy-row",
                name: tr("Tidy memory"),
                mark: Icon::new(if on { IconName::Moon } else { IconName::Pause })
                    .size_3p5()
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
                on,
                next: None,
                actions: Self::tidy_row_actions(folder, on, cx),
                said: (!on).then(|| tr("Paused").to_owned()),
                facts: vec![trf(after, &[&tidy.at])],
            },
            cx.listener(|this, _, window, cx| this.show_page(PageView::Upkeep, window, cx)),
            cx,
        );
        Some(BuiltIn { rank, element })
    }

    /// Pause or Resume, and the menu of the row of the tidy-up.
    fn tidy_row_actions(folder: String, on: bool, cx: &Context<Self>) -> Div {
        let (icon, word) = if on {
            (IconName::Pause, "Pause")
        } else {
            (IconName::CirclePlay, "Resume")
        };
        let turned = folder.clone();
        let toggle = Button::new("row-tidy-toggle")
            .debug_selector(|| "row-tidy-toggle".to_owned())
            .ghost()
            .xsmall()
            .icon(icon)
            .tooltip(tr(word))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.turn_tidy(&turned, !on, cx);
            }));
        let workbench = cx.weak_entity();
        let menu = Button::new("row-tidy-menu")
            .ghost()
            .xsmall()
            .icon(IconName::Ellipsis)
            .dropdown_menu(move |menu, _, _| {
                let (toggled, opened) = (workbench.clone(), workbench.clone());
                let folder = folder.clone();
                menu.item(PopupMenuItem::new(tr(word)).on_click(move |_, _, cx| {
                    let _ = toggled.update(cx, |this, cx| this.turn_tidy(&folder, !on, cx));
                }))
                .separator()
                .item(PopupMenuItem::new(tr("Tidy memory settings")).on_click(
                    move |_, window, cx| {
                        let _ = opened.update(cx, |this, cx| {
                            this.show_page(PageView::Upkeep, window, cx);
                        });
                    },
                ))
            });
        row_actions("tidy-row", toggle, menu, cx)
    }

    fn turn_tidy(&mut self, folder: &str, on: bool, cx: &mut Context<Self>) {
        let now = Timestamp::now().as_second();
        self.change_tidy(folder, |tidy| tidy.turn(on, now), cx);
    }

    /// The page "Memory upkeep" of the settings.
    pub(super) fn upkeep_page(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let tidy = self
            .bots
            .tidies
            .get(&bot.folder)
            .cloned()
            .unwrap_or_default();
        let note = |text: String| div().text_xs().text_color(muted).child(text);
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .pb_4()
            .child(Self::crumb(bot, Some("Memory upkeep"), cx));
        if command(bot).is_none() {
            return content.child(note(
                tr("Tidy-up is not available for the agent of this bot.").to_owned(),
            ));
        }
        let folder = bot.folder.clone();
        let on = div()
            .id("tidy-on")
            .debug_selector(|| "tidy-on".to_owned())
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(div().flex_1().child(tr("Tidy memory")))
            .child(switch(tidy.on, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                let on = this.bots.tidies.get(&folder).is_none_or(|tidy| tidy.on);
                this.turn_tidy(&folder, !on, cx);
            }));
        let running = self.bots.tidying.as_deref() == Some(&bot.folder);
        let run = button(
            "tidy-now",
            if running {
                tr("Tidying…")
            } else {
                tr("Tidy now")
            },
            false,
            cx,
        )
        .debug_selector(|| "tidy-now".to_owned())
        .on_click(cx.listener(|this, _, window, cx| this.tidy_now(window, cx)));
        content
            .child(on)
            .child(note(tr("Merge duplicates, flag changes, organize topics and move old notes to memory/archive.md. Only memory files change.").to_owned()))
            .children(tidy.turned_off.as_ref().map(|why| {
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(trf(
                        "Turned off after 10 tidy-ups in a row failed. Last: {}",
                        &[tr_owned(why)],
                    ))
            }))
            .when(tidy.on, |content| content.child(Self::tidy_schedule(bot, &tidy, cx)))
            .child(div().flex().child(run))
            .children(
                tidy.error
                    .as_ref()
                    .filter(|_| tidy.turned_off.is_none())
                    .map(|why| {
                        div()
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(tr_owned(why).to_owned())
                    }),
            )
            .child(Self::tidy_review(page, tidy.last.as_ref(), cx))
    }

    /// How often and at what time.
    fn tidy_schedule(bot: &Bot, tidy: &Tidy, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let pick = |id: &'static str, label: String| {
            gpui_kit::component::button::Button::new(id)
                .debug_selector(move || id.to_owned())
                .label(label)
                .compact()
                .dropdown_caret(true)
        };
        let workbench = cx.weak_entity();
        let folder = bot.folder.clone();
        let chosen = tidy.every;
        let every = pick("tidy-every", tr(every_name(chosen)).to_owned()).dropdown_menu(
            move |mut menu, _, _| {
                for every in [TidyEvery::Night, TidyEvery::Week] {
                    let (workbench, folder) = (workbench.clone(), folder.clone());
                    menu = menu.item(
                        PopupMenuItem::new(tr(every_name(every)))
                            .checked(every == chosen)
                            .on_click(move |_, _, cx| {
                                let _ = workbench.update(cx, |this, cx| {
                                    this.change_tidy(&folder, |t| t.every = every, cx);
                                });
                            }),
                    );
                }
                menu
            },
        );
        let workbench = cx.weak_entity();
        let folder = bot.folder.clone();
        let now = tidy.at.clone();
        let at = pick("tidy-at", tidy.at.clone()).dropdown_menu(move |mut menu, _, _| {
            for slot in 0..48 {
                let time = format!("{:02}:{:02}", slot / 2, slot % 2 * 30);
                let (workbench, folder) = (workbench.clone(), folder.clone());
                let chosen = time == now;
                menu = menu.item(PopupMenuItem::new(time.clone()).checked(chosen).on_click(
                    move |_, _, cx| {
                        let time = time.clone();
                        let _ = workbench.update(cx, |this, cx| {
                            this.change_tidy(&folder, |t| t.at = time, cx);
                        });
                    },
                ));
            }
            menu.scrollable(true).max_h(px(320.))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(tr("Repeat")))
                    .child(every),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(tr("Run after")))
                    .child(at),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Uses the computer’s clock. Runs while orcxide is open.")),
            )
    }

    /// What the last tidy-up that changed something did.
    fn tidy_review(page: &BotPage, last: Option<&TidySummary>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let section = div().flex().flex_col().gap_1().text_xs();
        let Some(last) = last else {
            return section
                .text_color(muted)
                .child(tr("Not yet. The first runs after new chats."));
        };
        let at = Timestamp::from_second(last.at).map(|t| TimeZone::system().to_datetime(t));
        let at = at.map_or_default(|at| at.strftime("%F %R").to_string());
        let changes = if last.undone {
            tr("Undone · MEMORY.md is back as it was").to_owned()
        } else if last.changes() == 1 {
            tr("1 change").to_owned()
        } else {
            trf("{} changes", &[&last.changes().to_string()])
        };
        let lines = tidy_lines(last);
        let undoable = last.change.filter(|_| !last.undone).filter(|id| {
            let changes = page.history.as_ref().ok();
            changes.is_some_and(|all| all.iter().any(|c| c.id == *id && c.undoable()))
        });
        section
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(tr("Last tidied"))
                    .child(div().text_color(muted).child(at)),
            )
            .child(changes)
            .children(
                lines
                    .into_iter()
                    .map(|line| div().text_color(muted).child(line)),
            )
            .children(undoable.map(|id| {
                div().flex().child(
                    button("tidy-undo", tr("Undo"), false, cx)
                        .debug_selector(|| "tidy-undo".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_tidy_undo(id, window, cx);
                        })),
                )
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(muted)
                    .child(gpui_kit::component::Icon::new(IconName::Info))
                    .child(tr("The history of the memory has each change.")),
            )
    }
}

/// What the last tidy-up did, one thing on a line.
fn tidy_lines(last: &TidySummary) -> Vec<String> {
    let count = |one: &'static str, many: &'static str, n: usize| {
        if n == 1 {
            tr(one).to_owned()
        } else {
            trf(many, &[&n.to_string()])
        }
    };
    let mut lines: Vec<String> = last
        .learned
        .iter()
        .map(|fact| trf("Learned: {}", &[fact]))
        .collect();
    lines.extend(
        last.replaced
            .iter()
            .map(|fact| trf("Marked replaced: {}", &[fact])),
    );
    lines.extend(last.filed.iter().map(|(topic, n)| {
        trf(
            "Lines filed into memory/{}.md: {}",
            &[topic, &n.to_string()],
        )
    }));
    if last.moved > 0 {
        lines.push(count(
            "Moved 1 old line to memory/archive.md",
            "Moved {} old lines to memory/archive.md",
            last.moved,
        ));
    }
    if last.merged > 0 {
        lines.push(count(
            "Merged 1 repeated line",
            "Merged {} repeated lines",
            last.merged,
        ));
    }
    lines
}

const fn every_name(every: TidyEvery) -> &'static str {
    match every {
        TidyEvery::Night => "Every day",
        TidyEvery::Week => "Every 7 days",
    }
}

/// A failure as it is kept, in the language of the window when it is one of the known.
fn tr_owned(why: &str) -> &str {
    const KNOWN: [&str; 3] = [
        "The last tidy-up couldn't start.",
        "The last tidy-up didn't finish.",
        "The last tidy-up was stopped after 10 min.",
    ];
    KNOWN
        .iter()
        .find(|&&known| known == why)
        .map_or(why, |&known| tr(known))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::{LIMIT, ask, scripted};

    #[test]
    fn what_orcxide_or_an_automation_typed_is_not_the_owners() {
        let automations = ["Look at the queue".to_owned(), String::new()];
        assert!(scripted("Look at the queue\n\n{}", &automations));
        assert!(scripted(
            "Read /x/.groups/1-1.md and answer in the group chat \"A\" as it says.",
            &automations
        ));
        assert!(!scripted("Read the queue to me", &automations));
    }

    #[test]
    fn a_run_is_stopped_at_its_limit() {
        let directory = std::env::temp_dir().join(format!("orcxide-ask-{}", std::process::id()));
        let shell = Path::new("/bin/sh");
        let said = ask(
            shell,
            &["-c".to_owned(), "cat".to_owned()],
            &directory,
            "hello".to_owned(),
            LIMIT,
        );
        assert_eq!(said.as_deref(), Ok("hello"));
        let stopped = ask(
            shell,
            &["-c".to_owned(), "exec sleep 30".to_owned()],
            &directory,
            String::new(),
            Duration::from_millis(100),
        );
        assert_eq!(
            stopped,
            Err("The last tidy-up was stopped after 10 min.".to_owned())
        );
        drop(std::fs::remove_dir_all(directory));
    }
}
