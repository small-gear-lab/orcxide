// The queue of the messages written while an agent works, and what its rows offer and say, follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/queue/NativeChatQueuedMessageList.tsx
//   src/renderer/src/components/native-chat/queue/NativeChatQueuedMessageRowTools.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Messages that wait for the turn of the agent to end, and are then sent one for each turn.

use crate::workbench::agent_input::{Kept, MESSAGE_NOT_SENT};
use std::path::Path;
use std::time::{Duration, SystemTime};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use super::Chat;
use crate::i18n::tr;
use crate::status::Status;
use crate::workbench::composer::{AFTER_PASTE, Written};
use crate::workbench::{Id, Workbench};

/// What waits for the agent of one pane.
#[derive(Default)]
pub(in crate::workbench) struct Queue {
    pub(in crate::workbench) messages: Vec<String>,
    /// The agent they were written for.
    kind: String,
    /// When the agent had reported as one of them was sent: the next waits for it to report again.
    sent: Option<SystemTime>,
    /// The user stopped the agent: nothing is sent until they say so.
    paused: bool,
}

impl Queue {
    /// Keep a message that could not be sent, first, until the user says to go on.
    pub(in crate::workbench) fn put_back(&mut self, kind: &str, text: String) {
        kind.clone_into(&mut self.kind);
        self.messages.insert(0, text);
        self.paused = true;
    }
}

fn told(status_file: &Path) -> Option<SystemTime> {
    status_file.metadata().and_then(|m| m.modified()).ok()
}

/// What is done with a waiting message.
#[derive(Clone, Copy)]
enum Choice {
    Steer,
    Edit,
    Delete,
}

impl Workbench {
    /// Keep a message for later, when the agent shows a prompt that Enter would answer, or is busy with a turn and
    /// follow-ups are queued. `reverse` does the other of the two for this one message of a busy agent.
    pub(in crate::workbench) fn queue_message(&mut self, text: &str, reverse: bool) -> bool {
        let Some(chat) = &self.chat else {
            return false;
        };
        let held = self.prefs.chat.queue_follow_ups != reverse;
        if !(Self::asks_permission(chat) || held && Self::works(chat)) {
            return false;
        }
        let queue = self.sidebar.queued.entry(chat.pane).or_default();
        chat.kind().clone_into(&mut queue.kind);
        queue.messages.push(text.to_owned());
        true
    }

    /// Hold what waits for the agent of the chat.
    pub(super) fn pause_queue(&mut self) {
        let pane = self.chat.as_ref().map(|chat| chat.pane);
        if let Some(queue) = pane.and_then(|pane| self.sidebar.queued.get_mut(&pane)) {
            queue.paused = true;
        }
    }

    fn send_message(&mut self, pane: Id, kind: &str, text: String, cx: &Context<Self>) {
        self.snapshot_before(pane, kind, &text, cx);
        let writes = vec![
            (Duration::ZERO, Written::Paste(text.clone())),
            (AFTER_PASTE, Written::Keys(b"\r".to_vec())),
        ];
        let kept = Kept::Message {
            text,
            attached: Vec::new(),
        };
        self.write_to(pane, kind, writes, kept, cx);
    }

    /// Send the first message that waits for the agent of the chat, without waiting for its turn to end.
    pub(in crate::workbench) fn steer_queued(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choose_queued(0, Choice::Steer, window, cx);
    }

    /// Send the first message of each queue whose agent is done with its turn.
    pub(in crate::workbench) fn send_queued(&mut self, cx: &mut Context<Self>) {
        let ready: Vec<(Id, Option<SystemTime>)> = self
            .sidebar
            .queued
            .iter()
            .filter(|(_, queue)| !queue.paused && !queue.messages.is_empty())
            .filter_map(|(&pane, queue)| {
                let held = self.panes.get(&pane)?;
                let file = held.status_file.clone().or_else(|| {
                    let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
                    let mut of = tabs.filter(|t| self.agent_pane(t) == Some(pane));
                    of.find_map(|tab| tab.status_file.clone())
                })?;
                let now = told(&file);
                // Never into the shell that is left when an agent ends.
                let takes = held.view.read(cx).read_by(&self.reader(Some(&queue.kind)));
                (takes && Status::read(&file) == Some(Status::Done) && queue.sent != now)
                    .then_some((pane, now))
            })
            .collect();
        for (pane, now) in ready {
            let Some(queue) = self.sidebar.queued.get_mut(&pane) else {
                continue;
            };
            queue.sent = now;
            let text = queue.messages.remove(0);
            let kind = queue.kind.clone();
            self.send_message(pane, &kind, text, cx);
            cx.notify();
        }
    }

    fn choose_queued(
        &mut self,
        at: usize,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &self.chat else {
            return;
        };
        let (pane, input) = (chat.pane, chat.composer.input.clone());
        let kind = chat.kind().to_owned();
        // Enter would answer the prompt.
        if matches!(choice, Choice::Steer) && Self::asks_permission(chat) {
            return;
        }
        // One that cannot be sent stays where it is.
        if matches!(choice, Choice::Steer) && !self.agent_reads(pane, Some(&kind), cx) {
            self.say_not_sent(pane, MESSAGE_NOT_SENT, cx);
            return;
        }
        let Some(queue) = self.sidebar.queued.get_mut(&pane) else {
            return;
        };
        if at >= queue.messages.len() {
            return;
        }
        let text = queue.messages.remove(at);
        match choice {
            Choice::Steer => self.send_message(pane, &kind, text, cx),
            Choice::Edit => input.update(cx, |input, cx| {
                let draft = input.value();
                let value = if draft.trim().is_empty() {
                    text
                } else {
                    format!("{draft}\n{text}")
                };
                input.set_value(value, window, cx);
            }),
            Choice::Delete => {}
        }
        cx.notify();
    }

    /// The rows above the field, when something waits.
    pub(super) fn queue_view(&self, chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let queue = self.sidebar.queued.get(&chat.pane)?;
        if queue.messages.is_empty() {
            return None;
        }
        let rows = queue.messages.iter().enumerate().map(|(at, text)| {
            let tool = |name: &'static str, label: &'static str, choice: Choice| {
                Button::new((name, at))
                    .debug_selector(move || format!("{name}-{at}"))
                    .ghost()
                    .xsmall()
                    .label(tr(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_queued(at, choice, window, cx);
                    }))
            };
            div()
                .debug_selector(move || format!("queued-{at}"))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(div().flex_1().min_w_0().truncate().child(text.clone()))
                .child(tool("queued-steer", "Steer", Choice::Steer))
                .child(tool("queued-edit", "Edit message", Choice::Edit))
                .child(tool("queued-delete", "Delete", Choice::Delete))
        });
        let resume = queue.paused.then(|| {
            let pane = chat.pane;
            div().flex().gap_2().child(tr("Paused")).child(
                Button::new("queued-resume")
                    .debug_selector(|| "queued-resume".to_owned())
                    .outline()
                    .xsmall()
                    .label(tr("Resume"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(queue) = this.sidebar.queued.get_mut(&pane) {
                            queue.paused = false;
                            cx.notify();
                        }
                    })),
            )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Queued messages")),
                )
                .children(rows)
                .children(resume),
        )
    }
}
