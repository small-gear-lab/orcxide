// The notes of automation results in a bot's Home Chat follow Orca (https://github.com/stablyai/orca), commit
// 1809e79ac12c:
//   src/renderer/src/components/native-chat/automation-run/NativeChatAutomationResultRow.tsx
//   src/shared/bots/automations/bot-automation-result-note.ts (the wording)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the automations of a bot left for its Home Chat: shown as rows of its chat, and above its terminal while the
//! agent has not read it. What is to be typed there is typed once the chat can take it.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{Bot, ChatResults, HomeChat, Message, NoteSeen, Owed, ResultNote};

use super::bot_home::one_line;
use super::bot_items::To;
use super::dialog::button;
use super::{Overlay, Tab, Workbench};
use crate::automations::{RunsIn, Store};
use crate::cli::automation::RUN_KEY;
use crate::i18n::{tr, trf};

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
            cx.notify();
        }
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
        messages: &[Message],
        working: bool,
        status: &std::path::Path,
        cx: &Context<Self>,
    ) -> Vec<(usize, AnyElement)> {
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
        let starts = super::chat::row_times(messages, working);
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
