// The rows of the mail between agents and of the mail that still waits follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/native-chat/messages/rows/NativeChatAgentMessageCard.tsx
//   src/renderer/src/components/native-chat/messages/rows/agent-message-row-lead.ts
//   src/renderer/src/components/native-chat/queue/NativeChatWaitingAgentMailRows.tsx
//   src/renderer/src/components/native-chat/queue/NativeChatWaitingAgentMailActions.tsx
//   src/shared/orchestration/workers/orca-dispatch-status-prompt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What other agents say to the agent of a chat: a task, mail and a bot's message, each as one row that opens, and
//! the mail that the agent has not been told of.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Chat, rows};
use crate::cli::Mail;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;
use crate::workbench::sidebar::avatar_of;
use orcxide_core::{Bot, Message};

/// A message between agents.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Card {
    /// The words before the message: "Task from an agent", "Update from Parser".
    pub(super) lead: String,
    /// Its first line.
    pub(super) preview: String,
    pub(super) body: String,
    /// The name of who sent it, where it says one.
    pub(super) from: Option<String>,
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// The task of a worker without what orcxide tells every worker.
fn task(text: &str, from: Option<&str>) -> Option<Card> {
    let body = crate::cli::typed_task(text)?;
    Some(Card {
        lead: trf("Task from {}", &[from.unwrap_or_else(|| tr("an agent"))]),
        preview: first_line(body),
        body: body.to_owned(),
        from: None,
    })
}

/// A message typed to a bot by another agent.
fn bot_mail(text: &str) -> Option<Card> {
    let message = crate::cli::typed_message(text)?;
    Some(Card {
        lead: trf("Message from {}", &[message.from]),
        from: Some(message.from.to_owned()),
        preview: message.subject,
        body: message.body,
    })
}

fn lead_of(mail: &Mail) -> String {
    mail.worker.as_ref().map_or_else(
        || trf("Message from {}", &[tr("an agent")]),
        |worker| trf("Update from {}", &[worker]),
    )
}

fn whole(mail: &Mail) -> String {
    [mail.subject.as_str(), mail.body.as_str()]
        .join("\n\n")
        .trim()
        .to_owned()
}

/// The `count` messages that a notice typed at `at` was about: the last ones that were there then.
fn announced(mail: &[Mail], count: usize, at: i64) -> Option<Card> {
    let there: Vec<&Mail> = mail.iter().filter(|m| m.at <= at && !m.waiting).collect();
    let told = there.get(there.len().checked_sub(count)?..)?;
    let newest = told.last()?;
    let mut lead = lead_of(newest);
    if told.len() > 1 {
        lead = format!("{lead} +{}", told.len() - 1);
    }
    Some(Card {
        lead,
        preview: first_line(&newest.subject),
        body: told
            .iter()
            .map(|m| whole(m))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        from: None,
    })
}

fn card(message: &Message, mail: &[Mail], coordinator: Option<&str>) -> Option<Card> {
    if !message.from_user {
        return None;
    }
    let text = message.text.trim();
    crate::cli::noticed(text).map_or_else(
        || task(text, coordinator).or_else(|| bot_mail(text)),
        |count| announced(mail, count, message.at.unwrap_or(i64::MAX)),
    )
}

/// The line of a message between agents, behind the mark of its sender where there is one.
fn line(card: &Card, mark: Option<Stateful<Div>>) -> Div {
    div()
        .flex()
        .gap_2()
        .min_w_0()
        .children(mark)
        .child(div().flex_none().child(card.lead.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(card.preview.clone()),
        )
}

impl Workbench {
    /// The task or mail that `message` is, when it is one.
    pub(super) fn mail_of(chat: &Chat, message: &Message) -> Option<Card> {
        card(
            message,
            &chat.workers.mail,
            chat.workers.coordinator.as_deref(),
        )
    }

    /// A task or mail that was typed to the agent, as one row that opens. `None` for anything else.
    pub(super) fn mail_card(
        chat: &Chat,
        index: usize,
        message: &Message,
        bots: &[Bot],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let card = Self::mail_of(chat, message)?;
        Some(Self::told_card(chat, index, message, (&card, bots), cx))
    }

    /// A card as one line, which opens to all it says.
    pub(super) fn told_card(
        chat: &Chat,
        index: usize,
        message: &Message,
        (card, bots): (&Card, &[Bot]),
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = format!(
            "mail-{}",
            message
                .at
                .map_or_else(|| index.to_string(), |at| at.to_string())
        );
        let open = chat.opened.contains(&key);
        // A bot that sent it is told by its picture too, as in Orca.
        let sender = (card.from.as_deref()).and_then(|from| bots.iter().find(|b| b.name == from));
        div()
            .debug_selector(move || format!("agent-mail-{index}"))
            .flex()
            .flex_col()
            .child(
                line(
                    card,
                    sender.map(|bot| {
                        let picture = avatar_of(bot, px(14.)).text_size(px(9.));
                        div()
                            .id(("mail-sender", index))
                            .debug_selector(move || format!("mail-sender-{index}"))
                            .child(picture)
                    }),
                )
                .id(("agent-mail", index))
                .cursor_pointer()
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx))),
            )
            .when(open, |row| {
                let noting = Self::noting(chat.pane, cx);
                row.child(rows::words(index * 16 + 15, &card.body, noting))
            })
            .into_any_element()
    }

    /// The mail that waits for the agent, with what can be done before it takes it.
    pub(super) fn waiting_mail(chat: &Chat, cx: &Context<Self>) -> Option<AnyElement> {
        let waiting: Vec<&Mail> = chat.workers.mail.iter().filter(|m| m.waiting).collect();
        if waiting.is_empty() {
            return None;
        }
        let rows = waiting.into_iter().enumerate().map(|(at, mail)| {
            let card = Card {
                lead: lead_of(mail),
                preview: first_line(&mail.subject),
                body: whole(mail),
                from: None,
            };
            // It opens as the rows of the conversation do, so that it can be read before it is sent or deleted.
            let key = format!("waiting-{}", mail.id);
            let open = chat.opened.contains(&key);
            let opener = SharedString::from(format!("mail-open-{at}"));
            let send = format!("mail-send-{at}");
            let delete = format!("mail-delete-{at}");
            let (id, lead) = (mail.id.clone(), card.lead.clone());
            let steered = mail.id.clone();
            let edited = chat.workers.editing.as_ref();
            if let Some((_, input)) = edited.filter(|(edited, _)| *edited == mail.id) {
                return Self::mail_editor(at, &card.lead, &mail.id, input, cx).into_any_element();
            }
            let edit = format!("mail-edit-{at}");
            let (edited, words) = (mail.id.clone(), whole(mail));
            let row = div()
                .debug_selector(move || format!("waiting-mail-{at}"))
                .flex()
                .items_center()
                .gap_2()
                .child(
                    line(&card, None)
                        .id(opener.clone())
                        .debug_selector(move || opener.to_string())
                        .flex_1()
                        .cursor_pointer()
                        .text_color(cx.theme().muted_foreground)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx))),
                )
                .child(
                    button(SharedString::from(send.clone()), tr("Steer"), false, cx)
                        .text_xs()
                        .debug_selector(move || send)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send_waiting_mail(&steered, cx);
                        })),
                )
                .child(
                    button(
                        SharedString::from(edit.clone()),
                        tr("Edit message"),
                        false,
                        cx,
                    )
                    .text_xs()
                    .debug_selector(move || edit)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_waiting_mail(&edited, &words, window, cx);
                    })),
                )
                .child(
                    button(SharedString::from(delete.clone()), tr("Delete"), false, cx)
                        .text_xs()
                        .debug_selector(move || delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_delete_mail(&id, &lead, window, cx);
                        })),
                );
            div()
                .flex()
                .flex_col()
                .child(row)
                .when(open, |column| {
                    let noting = Self::noting(chat.pane, cx);
                    column.child(
                        div()
                            .debug_selector(move || format!("waiting-mail-body-{at}"))
                            // Apart from the ids of the words of the messages, which count up from nothing.
                            .child(rows::words(usize::MAX - at, &card.body, noting)),
                    )
                })
                .into_any_element()
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)
                .into_any_element(),
        )
    }

    /// The field of the waiting message that is being edited.
    fn mail_editor(
        at: usize,
        lead: &str,
        id: &str,
        input: &Entity<TextareaState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = id.to_owned();
        let choose = |name: String, label: &'static str, primary: bool| {
            button(SharedString::from(name.clone()), tr(label), primary, cx)
                .text_xs()
                .debug_selector(move || name)
        };
        div()
            .debug_selector(move || format!("waiting-mail-{at}"))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(lead.to_owned()),
            )
            .child(Textarea::new(input))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        choose(format!("mail-cancel-{at}"), "Cancel", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(chat) = &mut this.chat {
                                    chat.workers.editing = None;
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(choose(format!("mail-save-{at}"), "Save", true).on_click(
                        cx.listener(move |this, _, _, cx| this.save_waiting_mail(&id, cx)),
                    )),
            )
            .into_any_element()
    }

    fn edit_waiting_mail(
        &mut self,
        id: &str,
        words: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 12)
                .default_value(words.to_owned())
        });
        if let Some(chat) = &mut self.chat {
            chat.workers.editing = Some((id.to_owned(), input));
            cx.notify();
        }
    }

    /// Put what was typed in place of the waiting message, unless the agent has it already.
    fn save_waiting_mail(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let Some((_, input)) = chat.workers.editing.take_if(|(edited, _)| edited == id) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        let Some(store) = &self.bots.automations else {
            return;
        };
        // An empty message is no edit: Delete is what takes one back.
        if !text.trim().is_empty() {
            match crate::cli::rewrite_mail(store, id, &text) {
                Ok(true) => {}
                Ok(false) => self
                    .sidebar
                    .report(tr("The agent has already taken this message.").to_owned()),
                Err(problem) => self.sidebar.report(problem),
            }
        }
        self.read_chat_workers(cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(in crate::workbench) fn type_in_waiting_mail(
        &self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = self.chat.as_ref().and_then(|c| c.workers.editing.as_ref());
        let (_, input) = editing.expect("edited");
        input.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
    }

    /// Tell the agent of the waiting mail now, in the turn it works in.
    /// Tell the agent of one waiting message now; the others wait on.
    fn send_waiting_mail(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let Some(pane) = self.panes.get(&chat.pane) else {
            return;
        };
        let Some(session) = pane.session else {
            return;
        };
        let ids = [id.to_owned()];
        let reader = self.reader(Some(chat.kind()));
        let notice = crate::cli::mail_notice(ids.len(), session);
        if !pane.view.read(cx).say(&reader, &notice) {
            self.sidebar
                .report(tr(crate::workbench::agent_input::MESSAGE_NOT_SENT).to_owned());
            cx.notify();
            return;
        }
        self.settle_mail(&ids, false, cx);
    }

    fn confirm_delete_mail(
        &mut self,
        id: &str,
        lead: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subject = self
            .chat
            .as_ref()
            .and_then(|chat| chat.workers.mail.iter().find(|m| m.id == id))
            .map_or_default(|mail| mail.subject.clone());
        let lines = vec![Line::Warning(trf(
            "The agent has not read this message, and will not get it: {}",
            &[&subject],
        ))];
        let ids = vec![id.to_owned()];
        let delete = Choice::new("delete-mail", "Delete", true, move |this, _, cx| {
            this.settle_mail(&ids, true, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(lead.to_owned(), lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn settle_mail(&mut self, ids: &[String], deleted: bool, cx: &mut Context<Self>) {
        let Some(store) = &self.bots.automations else {
            return;
        };
        if let Err(problem) = crate::cli::settle(store, ids, deleted) {
            self.sidebar.report(problem);
        }
        self.read_chat_workers(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Mail, announced, bot_mail, task};

    fn mail(subject: &str, at: i64, worker: Option<&str>) -> Mail {
        Mail {
            id: subject.to_owned(),
            worker: worker.map(str::to_owned),
            subject: subject.to_owned(),
            body: "body".to_owned(),
            at,
            waiting: false,
        }
    }

    #[test]
    fn a_task_and_a_bot_message_lose_what_orcxide_wrote_around_them() {
        let brief =
            crate::cli::preamble("task_1", "ctx_1", "term_2", "\nFix the parser\nand test it");
        let found = task(&brief, Some("Release")).expect("a task");
        assert_eq!(found.lead, "Task from Release");
        assert_eq!(found.preview, "Fix the parser");
        assert_eq!(found.body, "\nFix the parser\nand test it");
        let said = "Message from Ada: \"Look\" \"two\\nlines\" [orcxide: This is from an agent.]";
        let found = bot_mail(said).expect("mail");
        assert_eq!(found.lead, "Message from Ada");
        assert_eq!(
            (found.preview.as_str(), found.body.as_str()),
            ("Look", "two\nlines")
        );
        assert_eq!(task("Message from me: hello", None), None);
    }

    #[test]
    fn a_notice_stands_for_the_mail_that_was_there_when_it_was_typed() {
        let typed = crate::cli::mail_notice(2, 4);
        assert_eq!(crate::cli::noticed(&typed), Some(2));
        let all = [
            mail("old", 1, None),
            mail("first", 2, None),
            mail("second", 3, Some("Parser")),
            mail("later", 9, None),
        ];
        let found = announced(&all, 2, 5).expect("a card");
        assert_eq!(found.lead, "Update from Parser +1");
        assert_eq!(found.preview, "second");
        assert_eq!(found.body, "first\n\nbody\n\n---\n\nsecond\n\nbody");
        assert_eq!(announced(&all, 4, 3), None);
    }
}
