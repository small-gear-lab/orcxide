// The notes of automation results in a bot's Home Chat follow Orca (https://github.com/stablyai/orca), commit
// 1809e79ac12c:
//   src/renderer/src/components/native-chat/automation-run/NativeChatAutomationResultRow.tsx
//   src/shared/bots/automations/bot-automation-result-note.ts (the wording)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the automations of a bot left for its Home Chat: shown as rows of its chat, and above its terminal while the
//! agent has not read it. What is to be typed there is typed once the chat can take it.

use std::fs;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    Bot, ChatNotes, ChatResults, HomeChat, NoteSeen, Owed, OwedChat, ResultNote, session_cache,
    sessions_where,
};

use super::bot_home::one_line;
use super::bot_items::To;
use super::dialog::button;
use super::{Overlay, Tab, Workbench};
use crate::automations::{RunsIn, Store};
use crate::cli::automation::RUN_KEY;
use crate::i18n::{tr, trf};
use crate::status::session_file;

/// What a bot's Home Chat has from its automations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct HomeNotes {
    /// Where the Home Chat reports.
    tab: Option<PathBuf>,
    notes: Vec<ResultNote>,
}

fn when(at: i64) -> String {
    Timestamp::from_second(at).map_or_default(|at| {
        TimeZone::system()
            .to_datetime(at)
            .strftime("%F %R")
            .to_string()
    })
}

/// Before which row of a chat what happened `at` a time stands: before the first row whose message came after it.
pub(super) fn place(starts: &[Option<i64>], at: i64) -> usize {
    let after = starts
        .iter()
        .position(|start| start.is_some_and(|start| start > at));
    after.unwrap_or(starts.len())
}

impl Workbench {
    /// Read what waits for the Home Chats, and type what is to be typed there.
    pub(super) fn follow_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name_mailed_chats();
        self.read_bot_telegram(cx);
        self.read_bot_lark(cx);
        self.read_bot_composio(cx);
        let mut results = std::collections::HashMap::new();
        for bot in self.bots.list.clone() {
            let kept = ChatResults::new(&bot.home);
            // What the bots are owed is given once, by the main window.
            if !self.is_secondary() {
                for owed in kept.owed() {
                    self.give_words(&bot, &kept, &owed, window, cx);
                }
            }
            let notes = kept.notes();
            if !notes.is_empty() {
                let tab = HomeChat::read(&bot.home).and_then(|home| home.tab);
                results.insert(bot.folder.clone(), HomeNotes { tab, notes });
            }
        }
        if self.read_cards() {
            self.bots.setups.stale();
            cx.notify();
        }
        self.follow_setups(cx);
        if results != self.bots.results {
            self.bots.results = results;
            cx.notify();
        }
    }

    fn give_words(
        &mut self,
        bot: &Bot,
        kept: &ChatResults,
        owed: &Owed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The prompt of an automation that was removed or moved meanwhile is dropped.
        if let Some(name) = owed.key.strip_prefix(RUN_KEY) {
            let all = self.bots.automations.as_ref().map(Store::automations);
            let Some(Ok(all)) = all else {
                return;
            };
            let there = all
                .iter()
                .any(|a| a.name == name && a.directory == bot.home && a.runs_in == RunsIn::Chat);
            if !there {
                let _ = kept.take(&owed.key);
                return;
            }
        }
        let home = Self::home_of(bot);
        match &owed.chat {
            Some(OwedChat::New(title)) => {
                return self.give_new_chat(bot, kept, &owed.key, title, window, cx);
            }
            // The Home Chat by its id is the Home Chat.
            Some(chat @ OwedChat::Session(id))
                if home.as_ref().and_then(|home| home.session.as_ref()) != Some(id) =>
            {
                return self.give_chat(bot, kept, &owed.key, chat, window, cx);
            }
            Some(chat @ OwedChat::Status(file))
                if home.as_ref().and_then(|home| home.tab.as_ref()) != Some(file)
                    && !matches!(self.chat_of(Some(file), cx), To::Gone) =>
            {
                return self.give_chat(bot, kept, &owed.key, chat, window, cx);
            }
            _ => {}
        }
        let to = self.home_chat_of(bot, cx);
        // What cannot be taken up stays owed.
        match &to {
            To::Later => return,
            To::Gone if self.bot_launch(bot).is_none() => return,
            To::Gone | To::Pane(_) => {}
        }
        let words = match kept.take(&owed.key) {
            Ok(Some(words)) => words,
            Ok(None) => return,
            Err(error) => {
                self.sidebar
                    .report(format!("{}: {error}", bot.home.display()));
                return;
            }
        };
        if let To::Pane(view) = to {
            if !view.read(cx).say(&self.reader(None), &one_line(&words))
                && let Err(error) = kept.owe(&owed.key, &words)
            {
                self.sidebar
                    .report(format!("{}: {error}", bot.home.display()));
            }
        } else {
            self.in_home(&bot.home, window, cx, |this, window, cx| {
                this.say_to_home(bot, &words, window, cx);
            });
        }
        cx.notify();
    }

    /// Name the chats that mail started, once their agents said which conversations they are.
    fn name_mailed_chats(&mut self) {
        self.bots.chat_names.retain(|(file, home, name)| {
            let said = fs::read_to_string(session_file(file)).unwrap_or_default();
            let id = said.trim();
            if id.is_empty() {
                return true;
            }
            if let Err(error) = ChatNotes::rename(home, id, name) {
                eprintln!("orcxide: {}: {error}", home.display());
            }
            false
        });
    }

    /// Take what waits under `key`, to type it now.
    fn taken(&mut self, bot: &Bot, kept: &ChatResults, key: &str) -> Option<String> {
        kept.take(key).unwrap_or_else(|error| {
            self.sidebar
                .report(format!("{}: {error}", bot.home.display()));
            None
        })
    }

    /// Start a chat of `bot` with what was mailed to a new one, under its subject.
    fn give_new_chat(
        &mut self,
        bot: &Bot,
        kept: &ChatResults,
        key: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bot_launch(bot).is_none() {
            return;
        }
        let Some(words) = self.taken(bot, kept, key) else {
            return;
        };
        let title = one_line(title);
        self.in_home(&bot.home, window, cx, |this, window, cx| {
            if this.start_bot_chat(bot, Some(&one_line(&words)), window, cx) {
                let at = this.workspace().current;
                let tab = &mut this.workspace_mut().tabs[at];
                tab.custom_title = Some(title.clone()).filter(|title| !title.is_empty());
                if let Some(file) = tab.status_file.clone() {
                    this.bots.chat_names.push((file, bot.home.clone(), title));
                }
            }
        });
        cx.notify();
    }

    /// Type what was mailed to another chat of `bot` than its Home Chat: into its tab, else into the conversation
    /// continued. One that is not found any more leaves it to the Home Chat.
    fn give_chat(
        &mut self,
        bot: &Bot,
        kept: &ChatResults,
        key: &str,
        chat: &OwedChat,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (file, session) = match chat {
            OwedChat::Status(file) => (Some(file.clone()), None),
            OwedChat::Session(id) => {
                let file = self.panes.values().find_map(|pane| {
                    let file = pane.status_file.as_ref()?;
                    let said = fs::read_to_string(session_file(file)).ok()?;
                    (said.trim() == id).then(|| file.clone())
                });
                (file, Some(id.clone()))
            }
            OwedChat::New(_) => return,
        };
        match self.chat_of(file.as_ref(), cx) {
            To::Later => {}
            To::Pane(view) => {
                let Some(words) = self.taken(bot, kept, key) else {
                    return;
                };
                if !view.read(cx).say(&self.reader(None), &one_line(&words)) {
                    self.owe_again(bot, kept, key, words, Some(chat.clone()));
                }
                cx.notify();
            }
            To::Gone => {
                let Some(id) = session else {
                    return;
                };
                let Some(words) = self.taken(bot, kept, key) else {
                    return;
                };
                self.say_to_session(bot, id, key.to_owned(), words, window, cx);
            }
        }
    }

    fn owe_again(
        &mut self,
        bot: &Bot,
        kept: &ChatResults,
        key: &str,
        words: String,
        chat: Option<OwedChat>,
    ) {
        let key = key.to_owned();
        if let Err(error) = kept.owe_to(Owed { key, words, chat }) {
            self.sidebar
                .report(format!("{}: {error}", bot.home.display()));
        }
    }

    /// Continue the conversation `id` of `bot` and type `words` into it.
    fn say_to_session(
        &self,
        bot: &Bot,
        id: String,
        key: String,
        words: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let places = self.session_places();
        let (home, wanted) = (bot.home.clone(), id.clone());
        let reading = cx.background_spawn(async move {
            places.into_iter().find_map(|(account, roots)| {
                let found = sessions_where(&roots, 1, session_cache().as_deref(), |s| {
                    s.id == wanted && s.directory.as_deref() == Some(home.as_path())
                });
                found.into_iter().next().map(|session| (account, session))
            })
        });
        let bot = bot.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let words = one_line(&words);
                let kept = ChatResults::new(&bot.home);
                let Some((account, session)) = found else {
                    this.owe_again(&bot, &kept, &key, words, None);
                    return;
                };
                this.in_home(&bot.home.clone(), window, cx, |this, window, cx| {
                    let before = this.workspace().tabs.len();
                    this.resume_session(account.as_deref(), &session, window, cx);
                    let opened = this.workspace().tabs.len() > before;
                    if let Some(name) = this.tab().filter(|_| opened).and_then(|t| t.name.clone()) {
                        this.paste_when_ready(words, name, window, cx);
                    } else {
                        let chat = Some(OwedChat::Session(id));
                        this.owe_again(&bot, &kept, &key, words, chat);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// The Home Chat's notes, when the chat that reports in `status` is that of the bot whose home is shown.
    fn home_notes(&self, status: Option<&std::path::Path>) -> Option<&[ResultNote]> {
        let bot = self.bot_here()?;
        let home = self.bots.results.get(&bot.folder)?;
        (status.is_some() && home.tab.as_deref() == status).then_some(home.notes.as_slice())
    }

    /// The rows that stand among the messages of the shown chat: the notes of automation results and the cards of
    /// bots, each with the row of the messages it stands before; `starts` says when the message of each of those rows
    /// was said.
    pub(super) fn chat_notes(
        &self,
        chat: &super::chat::Chat,
        cx: &Context<Self>,
    ) -> Vec<(usize, AnyElement)> {
        let status = chat.status_file.as_path();
        let notes = self.home_notes(Some(status)).into_iter().flatten();
        let mut rows: Vec<(i64, AnyElement)> = notes
            .map(|note| (note.at, self.note_row(note, cx)))
            .collect();
        let cards = self.chat_cards(status, cx).into_iter();
        rows.extend(cards.map(|card| (card.at, card.element)));
        if rows.is_empty() {
            return Vec::new();
        }
        rows.sort_by_key(|(at, _)| *at);
        let starts = super::chat::row_times(chat);
        rows.into_iter()
            .map(|(at, row)| (place(&starts, at), row))
            .collect()
    }

    /// What the agent of the Home Chat in `tab` has not read, and the cards of the chat that wait for the owner, to
    /// stand above its terminal.
    pub(super) fn unread_results(&self, tab: &Tab, cx: &Context<Self>) -> Option<AnyElement> {
        if self.chat_pane_of(tab).is_some() {
            return None;
        }
        let status = tab.status_file.as_deref();
        let notes = self.home_notes(status).into_iter().flatten();
        let mut unread: Vec<AnyElement> = notes
            .filter(|note| note.unread())
            .map(|note| self.note_row(note, cx))
            .collect();
        let cards = status.map(|status| self.chat_cards(status, cx));
        let cards = cards.into_iter().flatten().filter(|card| card.waits);
        unread.extend(cards.map(|card| card.element));
        (!unread.is_empty()).then(|| {
            div()
                .id("unread-results")
                .debug_selector(|| "unread-results".to_owned())
                .flex_none()
                .max_h(px(420.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .bg(cx.theme().background)
                .text_sm()
                .children(unread)
                .into_any_element()
        })
    }

    /// One result, which a click opens.
    fn note_row(&self, note: &ResultNote, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let run = note.run.clone();
        let open = self.bots.opened_results.contains(&run);
        let at = note.at;
        let lead = if note.event {
            tr("Event")
        } else {
            tr("Scheduled")
        };
        let status = if note.finished {
            tr("finished")
        } else {
            tr("couldn't finish")
        };
        let head = div()
            .id(SharedString::from(format!("result-{run}")))
            .debug_selector(move || format!("result-{at}"))
            .flex()
            .gap_2()
            .cursor_pointer()
            .child(div().flex_none().text_color(muted).child(lead))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(note.automation.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .when(!note.finished, |s| s.text_color(cx.theme().danger))
                    .child(status),
            )
            .child(div().flex_1())
            .child(div().flex_none().text_color(muted).child(when(note.at)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.bots.opened_results.remove(&run) {
                    this.bots.opened_results.insert(run.clone());
                }
                cx.notify();
            }));
        let body = open.then(|| self.result_body(note, cx));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(head)
            .children(body)
            .into_any_element()
    }

    fn result_body(&self, note: &ResultNote, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let name = self.bot_here().map_or_default(|bot| bot.name.clone());
        let caption = trf(
            match note.seen {
                NoteSeen::Read => "{} read this with your next message.",
                NoteSeen::Cleared => "Arrived before the chat was cleared. It won't go to {}.",
                NoteSeen::Unread => "{} hasn't read this yet. It goes with your next message.",
            },
            &[&name],
        );
        let id = SharedString::from(format!("result-text-{}", note.run));
        let (automation, run) = (note.automation.clone(), note.run.clone());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(TextView::markdown(id, note.result.clone()).selectable(true))
            .child(
                div()
                    .debug_selector(|| "result-caption".to_owned())
                    .text_xs()
                    .text_color(muted)
                    .child(caption),
            )
            .child(
                div().flex().child(
                    button(
                        SharedString::from(format!("open-run-{run}")),
                        tr("Open run"),
                        false,
                        cx,
                    )
                    .debug_selector(|| "open-run".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_run(&automation, &run, window, cx);
                    })),
                ),
            )
    }

    /// Show the run of an automation on its page.
    fn open_run(&mut self, name: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Some(Overlay::Automations) {
            self.toggle_automations(window, cx);
        }
        let history = self.bots.automations.as_ref().map(Store::history);
        let run = history.and_then(Result::ok).and_then(|mut history| {
            let runs = history.runs.remove(name)?;
            runs.into_iter().find(|run| run.id == id)
        });
        let opened = run.as_ref().map(|run| (name, run));
        self.show_runs(Some(name.to_owned()), opened, cx);
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::ResultNote;

    use super::place;

    /// The place of each note.
    fn places(starts: &[Option<i64>], notes: &[ResultNote]) -> Vec<usize> {
        notes.iter().map(|note| place(starts, note.at)).collect()
    }

    #[test]
    fn a_note_stands_before_what_was_said_after_it() {
        let note = |at| ResultNote {
            at,
            ..ResultNote::default()
        };
        let starts = [Some(10), None, Some(30)];
        assert_eq!(
            places(&starts, &[note(5), note(10), note(29), note(31)]),
            [0, 2, 2, 3]
        );
        assert_eq!(places(&[], &[note(1)]), [0]);
    }
}
