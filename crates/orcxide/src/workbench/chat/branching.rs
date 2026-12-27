// The words of forking from a response follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/messages/actions/NativeChatForkAction.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Going back to a message of a chat, and forking from a response: each starts the agent on a new conversation that
//! holds what came before. The conversation it is made from is left as it is.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use orcxide_core::{Message, Until, branch_conversation};

use super::Chat;
use crate::i18n::{tr, trf};
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::{Id, Workbench};

/// Whether this is the last words of the agent in a turn that is over.
fn ends_answer(messages: &[Message], index: usize, working: bool) -> bool {
    let answer = |message: &Message| message.said() && !message.from_user;
    let prompt = |message: &Message| message.said() && message.from_user;
    if !messages.get(index).is_some_and(answer) {
        return false;
    }
    for later in &messages[index + 1..] {
        if prompt(later) {
            return true;
        }
        if answer(later) {
            return false;
        }
    }
    !working
}

/// How many messages are no longer in a conversation that ends before the message at `index`.
fn left_behind(messages: &[Message], index: usize) -> usize {
    messages[index..].iter().filter(|m| m.said()).count()
}

impl Workbench {
    fn branches(chat: &Chat, message: &Message) -> bool {
        chat.kind() == "claude" && message.record.is_some() && message.said()
    }

    /// Whether the chat can go back to before the message at `index`.
    pub(super) fn rewinds(chat: &Chat, index: usize, message: &Message) -> bool {
        // Nothing comes before the first words of a conversation.
        Self::branches(chat, message) && message.from_user && (index > 0 || chat.more)
    }

    /// What can be done from the message at `index`: to go back to it, or to fork from it.
    pub(super) fn branch_actions(chat: &Chat, index: usize, cx: &Context<Self>) -> Option<Div> {
        let message = chat.messages.get(index)?;
        if !Self::branches(chat, message) {
            return None;
        }
        let button = |id: &'static str, label: &'static str| {
            Button::new((id, index))
                .debug_selector(move || format!("{id}-{index}"))
                .ghost()
                .xsmall()
                .label(tr(label))
        };
        let action = if message.from_user {
            if !Self::rewinds(chat, index, message) {
                return None;
            }
            button("rewind", "Rewind").on_click(cx.listener(move |this, _, window, cx| {
                this.ask_rewind(index, window, cx);
            }))
        } else if ends_answer(&chat.messages, index, Self::works(chat)) {
            button("fork", "Fork from this response")
                .tooltip(tr(
                    "The new chat includes this whole response, up to the end of its turn.",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.branch(index, Until::TurnEnd, window, cx);
                }))
        } else {
            return None;
        };
        Some(div().flex().justify_end().opacity(0.6).child(action))
    }

    /// Ask before the chat goes back to before the message at `index`.
    pub(super) fn ask_rewind(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        if Self::works(chat) {
            self.sidebar
                .report(tr("Available when chat is idle").to_owned());
            cx.notify();
            return;
        }
        let lost = left_behind(&chat.messages, index);
        let lost = if lost == 1 {
            tr("1 message leaves the conversation.").to_owned()
        } else {
            trf("{} messages leave the conversation.", &[&lost.to_string()])
        };
        let lines = vec![
            Line::Warning(lost),
            Line::Text(tr("Files the agent changed stay as they are.").to_owned()),
            Line::Text(
                tr("The agent is ended and started again without them. The conversation as it is now stays in Past Sessions.")
                    .to_owned(),
            ),
        ];
        let rewind = Choice::new("rewind-confirm", "Rewind", true, move |this, window, cx| {
            this.branch(index, Until::Before, window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Rewind to this message?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![rewind], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Start the agent of the chat on its conversation up to the message at `index`, in a new tab. A rewind ends the
    /// agent it was, and puts the words it went back to into the field.
    fn branch(&mut self, index: usize, until: Until, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let Some((message, (file, _))) = chat.messages.get(index).zip(chat.read.as_ref()) else {
            return;
        };
        let Some(record) = &message.record else {
            return;
        };
        let (agent, pane): (String, Id) = (chat.agent.clone(), chat.pane);
        let words = message.text.clone();
        let session = match branch_conversation(file, record, until) {
            Ok(session) => session,
            Err(error) => {
                let said = trf(
                    "The conversation could not be copied: {}",
                    &[&error.to_string()],
                );
                self.sidebar.report(said);
                cx.notify();
                return;
            }
        };
        let directory = self
            .panes
            .get(&pane)
            .and_then(|pane| pane.view.read(cx).working_directory());
        self.leave_chat(window, cx);
        if !self.resume(&agent, &session, directory, window, cx) {
            return;
        }
        if until == Until::Before {
            self.close_pane(pane, window, cx);
        }
        self.toggle_chat(window, cx);
        if until == Until::Before
            && let Some(chat) = &self.chat
        {
            let input = chat.composer.input.clone();
            input.update(cx, |input, cx| input.set_value(words, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Message;

    use super::{ends_answer, left_behind};

    fn said(from_user: bool) -> Message {
        Message {
            from_user,
            text: "words".to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        }
    }

    #[test]
    fn a_response_ends_with_its_turn_and_a_rewind_counts_what_goes() {
        let messages = [true, false, false, true, false].map(said);
        let ends = |working| {
            (0..5)
                .filter(|&i| ends_answer(&messages, i, working))
                .collect()
        };
        let over: Vec<usize> = ends(false);
        assert_eq!(over, [2, 4]);
        let busy: Vec<usize> = ends(true);
        assert_eq!(busy, [2]);
        assert_eq!(left_behind(&messages, 3), 2);
    }
}
