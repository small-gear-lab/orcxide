// Stopping a working agent from its chat follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/composer/controls/NativeChatComposerActions.tsx
//   src/renderer/src/components/native-chat/composer/submit/use-native-chat-composer-interrupt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The conversation of the agent in a tab as a chat: read from its session file, answered through its terminal.

mod find;
pub(super) mod queue;
mod tools;

use crate::groups::Item;
use crate::i18n::tr;
use crate::terminal_view::DraggedFile;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Message, Question, Roots, codex_questions_in, conversation, session_file_of};

use super::composer::Composer;
use super::dialog::button;
use super::question::Asked;
use super::{Id, Overlay, Tab, Workbench};
use crate::status::{Status, session_file};

/// The chat that is shown.
pub(super) struct Chat {
    pub(super) pane: Id,
    /// `claude` or `codex`, and the account.
    agent: String,
    pub(super) status_file: PathBuf,
    pub(super) messages: Vec<Message>,
    /// The session file and when it was read last.
    read: Option<(PathBuf, SystemTime)>,
    pub(super) composer: Composer,
    /// What the session of Codex waits to be answered.
    pub(super) codex_asks: Vec<Question>,
    pub(super) asked: Option<Asked>,
    scroll: ScrollHandle,
    /// The rows of tools that are open, by their calls.
    opened: HashSet<String>,
    /// The search, while it is open.
    find: Option<find::Find>,
}

impl Chat {
    /// `claude` or `codex`.
    pub(super) fn kind(&self) -> &str {
        self.agent.split(':').next().unwrap_or_default()
    }
}

impl Workbench {
    /// Show the agent of the tab as a chat, or its terminal again.
    pub(super) fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::Chat) {
            self.overlay = None;
            self.close_chat(cx);
            self.focus_active(window, cx);
            return;
        }
        // The agent runs in the first pane of its tab; the others were split off it.
        let Some((pane, agent, status_file)) = self.tab().and_then(|tab| {
            let pane = *tab.layout.panes().first()?;
            Some((pane, tab.agent.clone()?, tab.status_file.clone()?))
        }) else {
            self.sidebar
                .report(tr("there is no agent in this tab").to_owned());
            cx.notify();
            return;
        };
        let directory = self
            .panes
            .get(&pane)
            .and_then(|pane| pane.view.read(cx).working_directory());
        let composer = Composer::new(directory, window, cx);
        self.close_chat(cx);
        if let Some(draft) = self.sidebar.unsent.remove(&pane) {
            composer
                .input
                .update(cx, |input, cx| input.set_value(draft, window, cx));
        }
        self.chat = Some(Chat {
            pane,
            agent,
            status_file,
            messages: Vec::new(),
            read: None,
            composer,
            codex_asks: Vec::new(),
            asked: None,
            scroll: ScrollHandle::new(),
            opened: HashSet::new(),
            find: None,
        });
        self.overlay = Some(Overlay::Chat);
        self.cleanup = None;
        self.focus_active(window, cx);
        self.read_chat(window, cx);
        self.read_question(window, cx);
    }

    /// Whether the chat is of a pane of this tab.
    pub(super) fn chat_is_of(&self, tab: &Tab) -> bool {
        let panes = tab.layout.panes();
        self.chat
            .as_ref()
            .is_some_and(|chat| panes.contains(&chat.pane))
    }

    /// Whether the chat is on the screen: in front, or in another group.
    fn chat_shown(&self) -> bool {
        let tabs = &self.workspace().tabs;
        self.overlay == Some(Overlay::Chat)
            || self.split_shown()
                && self.workspace().groups.iter().any(|group| {
                    group.chat
                        && tabs.iter().any(|tab| {
                            group.shown == Some(Item::Terminal(tab.id)) && self.chat_is_of(tab)
                        })
                })
    }

    /// Forget the chat, but not what was not sent from its field.
    fn close_chat(&mut self, cx: &App) {
        let Some(chat) = self.chat.take() else {
            return;
        };
        let draft = chat.composer.input.read(cx).value();
        if !draft.trim().is_empty() {
            self.sidebar.unsent.insert(chat.pane, draft.to_string());
        }
    }

    /// Whether the agent of the tab keeps a conversation that can be shown as a chat.
    pub(super) fn can_chat(tab: &Tab) -> bool {
        let agent = tab.agent.as_deref().and_then(|a| a.split(':').next());
        matches!(agent, Some("claude" | "codex")) && tab.status_file.is_some()
    }

    /// Where the sessions of the agent of the chat are.
    fn chat_roots(&self, agent: &str) -> Option<Roots> {
        let account = agent.split_once(':').map(|(_, name)| name);
        self.session_places()
            .into_iter()
            .find(|(name, _)| name.as_deref() == account)
            .map(|(_, roots)| roots)
    }

    /// Read the session again when it changed.
    pub(super) fn read_chat(&self, window: &Window, cx: &Context<Self>) {
        let Some(chat) = self.chat.as_ref().filter(|_| self.chat_shown()) else {
            return;
        };
        let Some(roots) = self.chat_roots(&chat.agent) else {
            return;
        };
        let agent = chat.agent.split(':').next().unwrap_or_default().to_owned();
        let (status_file, last, pane) = (chat.status_file.clone(), chat.read.clone(), chat.pane);
        let reading = cx.background_spawn(async move {
            let id = std::fs::read_to_string(session_file(&status_file)).ok()?;
            let file = match &last {
                Some((file, _)) => file.clone(),
                None => session_file_of(&roots, &agent, id.trim())?,
            };
            let modified = file.metadata().and_then(|m| m.modified()).ok()?;
            if last.is_some_and(|(_, read)| read == modified) {
                return None;
            }
            let asks = (agent == "codex").then(|| codex_questions_in(&file));
            Some((conversation(&agent, &file), (file, modified), asks))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some((messages, read, asks)) = reading.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(chat) = this.chat.as_mut().filter(|c| c.pane == pane) {
                    chat.messages = messages;
                    chat.read = Some(read);
                    chat.codex_asks = asks.unwrap_or_default();
                    chat.scroll.scroll_to_bottom();
                    this.read_question(window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether Claude Code shows its permission prompt, which its hooks report as waiting.
    fn asks_permission(chat: &Chat) -> bool {
        chat.agent.split(':').next() == Some("claude")
            && Status::read(&chat.status_file) == Some(Status::Waiting)
    }

    /// Whether the agent of the chat is busy with a turn.
    fn works(chat: &Chat) -> bool {
        Status::read(&chat.status_file) == Some(Status::Working)
    }

    /// Interrupt the turn of the agent with the key its own interface takes; false when it does not work.
    pub(super) fn stop_agent(&mut self, cx: &App) -> bool {
        let Some(chat) = self.chat.as_ref().filter(|c| Self::works(c)) else {
            return false;
        };
        let Some(pane) = self.panes.get(&chat.pane) else {
            return false;
        };
        pane.view.read(cx).send_key(b"\x1b");
        // What waits is not for an agent that was stopped.
        self.pause_queue();
        true
    }

    /// Answer the permission prompt with the keys it takes: its first choice allows once, Escape refuses.
    pub(super) fn answer_permission(&self, allow: bool, cx: &App) {
        let Some(chat) = self.chat.as_ref().filter(|c| Self::asks_permission(c)) else {
            return;
        };
        if let Some(pane) = self.panes.get(&chat.pane) {
            pane.view
                .read(cx)
                .send_key(if allow { b"1" } else { b"\x1b" });
        }
    }

    fn permission_bar(cx: &Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(tr("The agent asks for permission")))
            .child(
                button("allow", tr("Allow"), true, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.answer_permission(true, cx))),
            )
            .child(
                button("deny", tr("Deny"), false, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.answer_permission(false, cx))),
            )
    }

    pub(super) fn chat_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(chat) = &self.chat else {
            return div().into_any_element();
        };
        let question = chat
            .asked
            .as_ref()
            .and_then(|asked| Self::question_view(asked, cx));
        // A question of the agent also counts as waiting; its keys would choose in it.
        let permission = chat.asked.is_none() && Self::asks_permission(chat);
        let asks = chat.asked.is_none()
            && !permission
            && Status::read(&chat.status_file) == Some(Status::Waiting);
        let found = self.found_in_chat(cx).map(|(message, ..)| message);
        let messages = chat.messages.iter().enumerate().map(|(index, message)| {
            let row = if message.tool {
                Self::tool_row(chat, index, message, cx)
            } else {
                Self::said_row(index, message)
            };
            div()
                .rounded_md()
                .when(found == Some(index), |row| {
                    row.debug_selector(move || format!("found-{index}"))
                        .bg(cx.theme().accent)
                })
                .child(row)
        });
        div()
            .id("chat")
            .debug_selector(|| "chat".to_owned())
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .text_sm()
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                if keys.key == "f" && keys.modifiers.control && !keys.modifiers.shift {
                    cx.stop_propagation();
                    this.find_in_chat(window, cx);
                }
            }))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                this.attach(dropped.paths(), cx);
            }))
            // A file of the explorer.
            .drag_over::<DraggedFile>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, dragged: &DraggedFile, _, cx| {
                this.attach(std::slice::from_ref(&dragged.0), cx);
            }))
            .child(
                div().flex().justify_end().child(
                    Button::new("show-terminal")
                        .debug_selector(|| "show-terminal".to_owned())
                        .ghost()
                        .xsmall()
                        .icon(IconName::SquareTerminal)
                        .label(tr("Show terminal"))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_chat(window, cx))),
                ),
            )
            .children(chat.find.as_ref().map(|find| self.chat_find_bar(find, cx)))
            .child(
                div()
                    .id("messages")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .overflow_y_scroll()
                    .track_scroll(&chat.scroll)
                    .children(messages)
                    .children(
                        chat.messages
                            .is_empty()
                            .then_some(tr("Nothing was said yet")),
                    ),
            )
            .children(asks.then_some(tr(
                "The agent asks for input: answer it in the terminal (Ctrl+Shift+M)",
            )))
            .children(permission.then(|| Self::permission_bar(cx)))
            .children(question)
            .children(self.queue_view(chat, cx))
            .child(Self::composer_view(&chat.composer, Self::works(chat), cx))
            .into_any_element()
    }

    /// What was said, under who said it.
    fn said_row(index: usize, message: &Message) -> AnyElement {
        let who = if message.from_user {
            tr("You")
        } else {
            tr("Agent")
        };
        div()
            .flex()
            .flex_col()
            .child(div().font_weight(FontWeight::BOLD).child(who))
            .child(TextView::markdown(("said", index), message.text.clone()))
            .into_any_element()
    }
}
