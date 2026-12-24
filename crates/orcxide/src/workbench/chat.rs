//! The conversation of the agent in a tab as a chat: read from its session file, answered through its terminal.

use crate::i18n::tr;
use std::path::PathBuf;
use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::TextView;
use gpui_kit::*;
use orcxide_core::{Message, Roots, conversation, session_file_of};

use super::dialog::button;
use super::{Id, Overlay, Tab, Workbench};
use crate::status::{Status, session_file};

/// The chat that is shown.
pub(super) struct Chat {
    pane: Id,
    /// `claude` or `codex`, and the account.
    agent: String,
    status_file: PathBuf,
    pub(super) messages: Vec<Message>,
    /// The session file and when it was read last.
    read: Option<(PathBuf, SystemTime)>,
    pub(super) input: Entity<InputState>,
    scroll: ScrollHandle,
    _events: Subscription,
}

impl Workbench {
    /// Show the agent of the tab as a chat, or its terminal again.
    pub(super) fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay == Some(Overlay::Chat) {
            self.overlay = None;
            self.chat = None;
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Message the agent")));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.say(window, cx);
            }
        });
        self.chat = Some(Chat {
            pane,
            agent,
            status_file,
            messages: Vec::new(),
            read: None,
            input,
            scroll: ScrollHandle::new(),
            _events: events,
        });
        self.overlay = Some(Overlay::Chat);
        self.cleanup = None;
        self.focus_active(window, cx);
        self.read_chat(window, cx);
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
        let Some(chat) = self
            .chat
            .as_ref()
            .filter(|_| self.overlay == Some(Overlay::Chat))
        else {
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
            Some((conversation(&agent, &file), (file, modified)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some((messages, read)) = reading.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(chat) = this.chat.as_mut().filter(|c| c.pane == pane) {
                    chat.messages = messages;
                    chat.read = Some(read);
                    chat.scroll.scroll_to_bottom();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Type what is in the field into the terminal of the agent, and send it.
    fn say(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let text = chat.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        if let Some(pane) = self.panes.get(&chat.pane) {
            pane.view.read(cx).say(&text);
            chat.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Whether Claude Code shows its permission prompt, which its hooks report as waiting.
    fn asks_permission(chat: &Chat) -> bool {
        chat.agent.split(':').next() == Some("claude")
            && Status::read(&chat.status_file) == Some(Status::Waiting)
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
        let permission = Self::asks_permission(chat);
        let asks = !permission && Status::read(&chat.status_file) == Some(Status::Waiting);
        let messages = chat.messages.iter().enumerate().map(|(index, message)| {
            if message.tool {
                return div()
                    .opacity(0.6)
                    .child(format!("▸ {}", message.text))
                    .into_any_element();
            }
            let text = message.text.clone();
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(if message.from_user {
                            tr("You")
                        } else {
                            tr("Agent")
                        }),
                )
                .child(TextView::markdown(("said", index), text))
                .into_any_element()
        });
        div()
            .id("chat")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .text_sm()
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
            .child(Input::new(&chat.input))
            .into_any_element()
    }
}
