// The queue of the messages written while an agent works, and what its rows offer and say, follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/queue/NativeChatQueuedMessageList.tsx
//   src/renderer/src/components/native-chat/queue/NativeChatQueuedMessageRowTools.tsx
// Moving a waiting message by dragging it or with the arrow keys follows it at commit ac959917b:
//   src/renderer/src/components/native-chat/queue/NativeChatQueuedMessageRows.tsx
// "Send all" and the one message it makes follow it at commit ac959917b:
//   src/renderer/src/components/native-chat/queue/NativeChatQueueHeader.tsx
//   src/main/native-chat/agent-session-journal/queued-messages/journal-domain-queue-batch-body.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Messages that wait for the turn of the agent to end, and are then sent one for each turn.

use crate::workbench::agent_input::{Kept, MESSAGE_NOT_SENT};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use crate::i18n::tr;
use crate::layout::Node;
use crate::saved::{Queued, SavedTab};
use crate::status::Status;
use crate::workbench::bots::FollowUps;
use crate::workbench::composer::{AFTER_PASTE, Written};
use crate::workbench::{Id, Workbench};

/// What waits for the agent of one pane.
pub(in crate::workbench) type Queue = Queued;

/// One message of all that waited, as Orca joins them.
fn combined(messages: &[String]) -> String {
    let numbered = messages.iter().enumerate();
    let parts = numbered.map(|(at, text)| format!("Queued {}\n\n{text}", at + 1));
    parts.collect::<Vec<_>>().join("\n\n---\n\n")
}

fn told(status_file: &Path) -> Option<SystemTime> {
    status_file.metadata().and_then(|m| m.modified()).ok()
}

/// A waiting message that is dragged to another place in its queue.
#[derive(Clone)]
struct Moved {
    pane: Id,
    at: usize,
    text: SharedString,
}

impl Render for Moved {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(320.))
            .px_2()
            .rounded_md()
            .bg(cx.theme().muted)
            .truncate()
            .child(self.text.clone())
    }
}

/// The grip of a row, and what has the keys when one is taken hold of.
#[derive(Default)]
pub(in crate::workbench) struct Grip {
    focus: Option<FocusHandle>,
    at: usize,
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
    pub(in crate::workbench) fn queue_message(
        &mut self,
        text: &str,
        reverse: bool,
        cx: &App,
    ) -> bool {
        let Some(chat) = &self.chat else {
            return false;
        };
        // The chats of bots have a setting of their own.
        let directory = self.directory_of_pane(chat.pane, cx);
        let of_bot = self.bot_of(directory.as_deref()).is_some();
        let queues = if of_bot {
            self.bots.follow_ups == FollowUps::Queue
        } else {
            self.prefs.chat.queue_follow_ups
        };
        let held = queues != reverse;
        if !(Self::holds_input(chat) || held && Self::works(chat)) {
            return false;
        }
        let queue = self.sidebar.queued.entry(chat.pane).or_default();
        chat.kind().clone_into(&mut queue.kind);
        queue.messages.push(text.to_owned());
        self.remember();
        true
    }

    /// Hold what waits for the agent of the chat.
    pub(super) fn pause_queue(&mut self) {
        let pane = self.chat.as_ref().map(|chat| chat.pane);
        if let Some(queue) = pane.and_then(|pane| self.sidebar.queued.get_mut(&pane)) {
            queue.paused = true;
            self.remember();
        }
    }

    /// The messages that wait in the panes of `layout`, by their sessions.
    pub(in crate::workbench) fn queues_to_save(&self, layout: &Node) -> Vec<(Id, Queued)> {
        let panes = layout.panes().into_iter();
        panes
            .filter_map(|id| {
                let queue = self.sidebar.queued.get(&id)?;
                let session = self.panes.get(&id)?.session?;
                (!queue.messages.is_empty()).then(|| (session, queue.clone()))
            })
            .collect()
    }

    /// Take back what waited when the window was closed. Where a new process stands in the place of the one that is
    /// gone, nothing is sent to it until the user says so.
    pub(in crate::workbench) fn restore_queues(
        &mut self,
        saved: &SavedTab,
        panes: &HashMap<Id, Id>,
        anew: &HashSet<Id>,
    ) {
        for (session, queue) in &saved.queued {
            if let Some(&pane) = panes.get(session) {
                let mut queue = queue.clone();
                queue.paused |= anew.contains(session);
                self.sidebar.queued.insert(pane, queue);
            }
        }
    }

    /// Keep what was said for the end of the turn where it is to wait there; what goes at once is the owner's.
    pub(in crate::workbench) fn kept_for_later(
        &mut self,
        pane: Id,
        text: Option<&str>,
        reverse: bool,
        cx: &Context<Self>,
    ) -> bool {
        let queued = text.is_some_and(|text| self.queue_message(text, reverse, cx));
        if !queued {
            self.owner_entered(pane, cx);
        }
        queued
    }

    /// The user entered something in the pane `id`: the turn that a bot's agent there opens with it is theirs.
    pub(in crate::workbench) fn owner_entered(&self, id: Id, cx: &App) {
        let directory = self.directory_of_pane(id, cx);
        if self.bot_of(directory.as_deref()).is_none() {
            return;
        }
        let own = self
            .panes
            .get(&id)
            .and_then(|pane| pane.status_file.clone());
        let file = own.or_else(|| {
            let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
            let mut of = tabs.filter(|t| self.agent_pane(t) == Some(id));
            of.find_map(|tab| tab.status_file.clone())
        });
        if let Some(file) = file {
            crate::turns::mark_typed(&file);
        }
    }

    fn send_message(&mut self, pane: Id, kind: &str, text: String, cx: &Context<Self>) {
        self.snapshot_before(pane, kind, &text, cx);
        self.owner_entered(pane, cx);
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
            .filter(|&(&pane, queue)| {
                self.care.rewinding != Some(pane) && !queue.paused && !queue.messages.is_empty()
            })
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
            self.remember();
            cx.notify();
        }
    }

    /// Send all that waits for the agent of the chat, as one message.
    fn send_all_queued(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let (pane, kind) = (chat.pane, chat.kind().to_owned());
        // Enter would answer the prompt.
        if Self::holds_input(chat) {
            return;
        }
        if !self.agent_reads(pane, Some(&kind), cx) {
            self.say_not_sent(pane, MESSAGE_NOT_SENT, cx);
            return;
        }
        let Some(queue) = self.sidebar.queued.get_mut(&pane) else {
            return;
        };
        let text = combined(&queue.messages);
        queue.messages.clear();
        queue.paused = false;
        self.send_message(pane, &kind, text, cx);
        self.remember();
        cx.notify();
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
        if matches!(choice, Choice::Steer) && Self::holds_input(chat) {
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
        self.remember();
        cx.notify();
    }

    /// Put the message at `from` in the place of the one at `to`.
    fn move_queued(&mut self, pane: Id, from: usize, to: usize, cx: &mut Context<Self>) {
        let Some(queue) = self.sidebar.queued.get_mut(&pane) else {
            return;
        };
        if from >= queue.messages.len() || to >= queue.messages.len() || from == to {
            return;
        }
        let message = queue.messages.remove(from);
        queue.messages.insert(to, message);
        self.sidebar.queue_grip.at = to;
        self.remember();
        cx.notify();
    }

    /// The handle at the start of a row: dragged, or clicked and moved with the Up and Down keys.
    fn queue_grip_of(&self, moved: Moved, cx: &Context<Self>) -> Stateful<Div> {
        let (pane, at) = (moved.pane, moved.at);
        let held = self
            .sidebar
            .queue_grip
            .focus
            .clone()
            .filter(|_| self.sidebar.queue_grip.at == at);
        div()
            .id(("queued-grip", at))
            .debug_selector(move || format!("queued-grip-{at}"))
            .flex_none()
            .opacity(0.)
            .group_hover("queued-row", |style| style.opacity(1.))
            .cursor_grab()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::empty().path("icons/grip-vertical.svg").size_3p5())
            .tooltip(|window, cx| {
                Tooltip::new(tr("Drag to reorder, or use the Up and Down arrow keys."))
                    .build(window, cx)
            })
            .when_some(held, |grip, focus| grip.track_focus(&focus).opacity(1.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    let focus = this
                        .sidebar
                        .queue_grip
                        .focus
                        .get_or_insert_with(|| cx.focus_handle());
                    focus.focus(window, cx);
                    this.sidebar.queue_grip.at = at;
                    // The focus stays here rather than going to what is around.
                    window.prevent_default();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let to = match event.keystroke.key.as_str() {
                    "up" => at.checked_sub(1),
                    "down" => Some(at + 1),
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(to) = to {
                    this.move_queued(pane, at, to, cx);
                }
            }))
            .on_drag(moved, |moved, _, _, cx| cx.new(|_| moved.clone()))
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
            let pane = chat.pane;
            let moved = Moved {
                pane,
                at,
                text: text.clone().into(),
            };
            let line = cx.theme().primary;
            div()
                .debug_selector(move || format!("queued-{at}"))
                .group("queued-row")
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .bg(cx.theme().muted)
                // Where it lands: below the row it passes going down, above it going up.
                .drag_over::<Moved>(move |row, moved, _, _| {
                    if moved.pane != pane || moved.at == at {
                        row
                    } else if moved.at < at {
                        row.border_b_2().border_color(line)
                    } else {
                        row.border_t_2().border_color(line)
                    }
                })
                .on_drop(cx.listener(move |this, moved: &Moved, _, cx| {
                    // One that was sent meanwhile is not the one that was picked up.
                    let queued = this.sidebar.queued.get(&moved.pane);
                    let there = queued.and_then(|queue| queue.messages.get(moved.at));
                    if moved.pane == pane && there.is_some_and(|text| *text == *moved.text) {
                        this.move_queued(pane, moved.at, at, cx);
                    }
                }))
                .child(self.queue_grip_of(moved, cx))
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
                            this.remember();
                            cx.notify();
                        }
                    })),
            )
        });
        let blocked = Self::holds_input(chat)
            .then(|| tr("Answer the pending request before sending the queue."));
        let send_all = (queue.messages.len() > 1).then(|| {
            Button::new("queued-send-all")
                .debug_selector(|| "queued-send-all".to_owned())
                .ghost()
                .xsmall()
                .label(tr("Send all"))
                .disabled(blocked.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.send_all_queued(cx)))
        });
        let why = blocked.filter(|_| send_all.is_some());
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Queued messages"))
                        .children(send_all),
                )
                .children(why.map(|why| div().text_color(cx.theme().muted_foreground).child(why)))
                .children(rows)
                .children(resume),
        )
    }
}
