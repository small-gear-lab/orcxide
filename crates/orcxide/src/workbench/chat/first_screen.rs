// A new bot's first screen follows Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/bots/create/BotFirstScreen.tsx
//   src/shared/bots/create/bot-setup-steps.ts
// "Details" of a failure and "Copy details" are from the first of these at commit 2f0351315a94.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Home Chat of a bot while its first turn runs: who it is, the steps of its setup, and what it finds as it
//! reads.

use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Aside, Bot, Message};

use super::bot_rows::{self, BotChat, Told};
use super::first_look::{self, State};
use super::{Chat, Workbench};
use crate::i18n::{tr, trf};
use crate::status::Status;
use crate::workbench::Id;
use crate::workbench::bot_cards::agent_name;
use crate::workbench::dialog::button;
use crate::workbench::sidebar::avatar_of;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Pending,
    Running,
    Done,
    Failed,
}

/// Why the agent got no answer, as the record says it last.
fn failure(messages: &[Message]) -> Option<&str> {
    let mut latest = messages.iter().rev();
    let said = latest.find(|message| message.aside == Some(Aside::Error))?;
    Some(said.text.trim()).filter(|text| !text.is_empty())
}

/// A bot that has not answered yet, and that nobody else has said a word to.
#[derive(Debug, PartialEq, Eq)]
struct Unanswered<'a> {
    /// What orcxide told it; none before that is in the record.
    kickoff: Option<&'a str>,
}

/// The bot of the chat while it has not answered. `fresh` says that it was just made.
fn unanswered<'a>(
    messages: &'a [Message],
    about: Option<&BotChat>,
    fresh: bool,
) -> Option<Unanswered<'a>> {
    if messages.is_empty() {
        return fresh.then_some(Unanswered { kickoff: None });
    }
    let about = about?;
    let mut kickoff = None;
    for message in messages {
        if message.from_user {
            match bot_rows::told(&message.text, about)? {
                Told::Kickoff => kickoff = Some(message.text.as_str()),
                _ => return None,
            }
        } else if !message.tool && !message.text.trim().is_empty() {
            return None;
        }
    }
    kickoff.map(|kickoff| Unanswered {
        kickoff: Some(kickoff),
    })
}

impl Workbench {
    /// The first screen is not come back to, once something was said in the chat of the new bot.
    pub(super) fn end_first_screen(&mut self, pane: Id) {
        let shown = self.bot_here().map(|bot| bot.folder.clone());
        let answered = self.chat_mut(pane).is_some_and(|chat| {
            let about = chat.bot.as_ref();
            !chat.messages.is_empty() && unanswered(&chat.messages, about, false).is_none()
        });
        if answered && self.bots.fresh == shown {
            self.bots.fresh = None;
        }
    }

    /// The first screen in the place of the conversation, while the bot sets itself up.
    pub(super) fn first_screen(&self, chat: &Chat, cx: &Context<Self>) -> Option<AnyElement> {
        let bot = self.bot_here()?;
        let fresh = self.bots.fresh.as_deref() == Some(bot.folder.as_str());
        let Unanswered { kickoff } = unanswered(&chat.messages, chat.bot.as_ref(), fresh)?;
        let status = Status::read(&chat.status_file);
        let failed = chat.sign_in.out
            || kickoff.is_some() && matches!(status, Some(Status::Done | Status::Failed));
        let started = status == Some(Status::Working) || chat.messages.iter().any(|m| !m.from_user);
        let (start, reply) = match (failed, started) {
            (true, true) => (Step::Done, Step::Failed),
            (true, false) => (Step::Failed, Step::Pending),
            (false, true) => (Step::Done, Step::Running),
            (false, false) => (Step::Running, Step::Pending),
        };
        let agent = agent_name(chat.kind()).to_owned();
        let retry = kickoff.filter(|_| failed);
        let steps = Self::setup_steps(chat, bot, &agent, (start, reply), retry, cx);
        let who = Self::who_is_new(bot, &agent, failed, cx);
        let read = Self::first_look_view(chat, failed, cx);
        let screen = div()
            .id("first-screen")
            .debug_selector(|| "first-screen".to_owned())
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px_4()
            .py_5()
            .child(
                div()
                    .w_full()
                    .max_w(px(384.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(who)
                    .child(steps)
                    .children(read),
            );
        Some(screen.into_any_element())
    }

    /// The bot, and what it is doing.
    fn who_is_new(bot: &Bot, agent: &str, failed: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let subtitle = if failed {
            tr("Couldn’t finish setting up").to_owned()
        } else {
            trf("Your new bot · runs your {}", &[agent])
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .child(avatar_of(bot, px(56.)))
            .child(
                div()
                    .pt_2()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(bot.name.clone()),
            )
            .child(div().text_color(muted).child(subtitle))
    }

    /// The steps of the setup, and "Try again" with what was told where it failed.
    fn setup_steps(
        chat: &Chat,
        bot: &Bot,
        agent: &str,
        (start, reply): (Step, Step),
        kickoff: Option<&str>,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let step = |id: &'static str, step: Step, label: String| {
            let mark = match step {
                Step::Running => Spinner::new().xsmall().into_any_element(),
                Step::Done => Icon::new(IconName::Check).size_3p5().into_any_element(),
                Step::Failed => Icon::new(IconName::X).size_3p5().into_any_element(),
                Step::Pending => div().size_3p5().into_any_element(),
            };
            let color = match step {
                Step::Pending => muted,
                Step::Failed => cx.theme().danger,
                _ => cx.theme().foreground,
            };
            div()
                .debug_selector(move || format!("{id}-{step:?}"))
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .text_color(color)
                .child(mark)
                .child(label)
        };
        let retry = kickoff.map(|words| {
            let (bot, words) = (bot.clone(), words.to_owned());
            div().flex().justify_end().pt_2().child(
                button("first-screen-retry", tr("Try again"), true, cx)
                    .debug_selector(|| "first-screen-retry".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.say_to_home(&bot, &words, window, cx);
                    })),
            )
        });
        div()
            .flex()
            .flex_col()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(step("step-create", Step::Done, tr("Create bot").to_owned()))
            .child(step("step-start", start, trf("Start {}", &[agent])))
            .child(step("step-reply", reply, tr("First message").to_owned()))
            .children(
                failure(&chat.messages)
                    .filter(|_| start == Step::Failed || reply == Step::Failed)
                    .map(|why| Self::setup_failure(chat, why, cx)),
            )
            .children(Self::chat_sign_in_row(chat, cx))
            .children(retry)
    }

    /// "Details" of why the setup failed, and what it unfolds with the way to copy it.
    fn setup_failure(chat: &Chat, why: &str, cx: &Context<Self>) -> Div {
        const OPEN: &str = "first-screen-details";
        const COPIED: &str = "first-screen-copied";
        let muted = cx.theme().muted_foreground;
        let open = chat.opened.contains(OPEN);
        let head = div()
            .id(OPEN)
            .debug_selector(|| OPEN.to_owned())
            .cursor_pointer()
            .flex()
            .gap_1()
            .text_xs()
            .text_color(muted)
            .child(if open { "▾" } else { "▸" })
            .child(tr("Details"))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_row(OPEN, cx)));
        let body = open.then(|| {
            let copied = chat.opened.contains(COPIED);
            let said = why.to_owned();
            let label = if copied {
                tr("Copied")
            } else {
                tr("Copy details")
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .child(why.to_owned())
                .child(
                    div().flex().justify_end().child(
                        button("first-screen-copy", label, true, cx)
                            .debug_selector(|| "first-screen-copy".to_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(said.clone()));
                                if !this
                                    .chat
                                    .as_ref()
                                    .is_some_and(|c| c.opened.contains(COPIED))
                                {
                                    this.toggle_row(COPIED, cx);
                                }
                            })),
                    ),
                )
        });
        div().flex().flex_col().gap_1().child(head).children(body)
    }

    /// What it found so far as it reads, one row an area.
    fn first_look_view(chat: &Chat, failed: bool, cx: &Context<Self>) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        let found = first_look::rows(&chat.messages, failed);
        let reading = found.iter().any(|row| row.state == State::Running);
        (!found.is_empty()).then(|| {
            let title = if reading || !failed {
                tr("Getting to know your setup…")
            } else {
                tr("Getting to know your setup")
            };
            let rows = found.iter().map(|row| {
                let mark = match row.state {
                    State::Running => Spinner::new().xsmall().into_any_element(),
                    State::Done => Icon::new(IconName::Check).size_3p5().into_any_element(),
                    State::Stopped => Icon::new(IconName::X).size_3p5().into_any_element(),
                };
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(div().pt_0p5().text_color(muted).child(mark))
                    .child(div().min_w_0().child(first_look::text(row)))
            });
            div()
                .debug_selector(|| "first-look".to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(title))
                .children(rows)
        })
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Message;

    use super::{BotChat, Unanswered, failure, unanswered};

    #[test]
    fn the_details_of_a_failure_are_the_last_error_of_the_agent() {
        let said = |text: &str, aside| Message {
            from_user: false,
            text: text.to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside,
            record: None,
        };
        let error = Some(orcxide_core::Aside::Error);
        let messages = [
            said("first", error.clone()),
            said("Overloaded ", error),
            said("words", None),
        ];
        assert_eq!(failure(&messages), Some("Overloaded"));
        assert_eq!(failure(&messages[2..]), None);
    }

    #[test]
    fn the_first_screen_stands_until_the_bot_or_its_owner_says_something() {
        let about = BotChat {
            name: "Scout".to_owned(),
            prompts: Vec::new(),
        };
        let said = |from_user, text: &str| Message {
            from_user,
            text: text.to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        };
        let kickoff = said(true, "orcxide: you were just created. Set yourself up.");
        let none = Unanswered { kickoff: None };
        assert_eq!(unanswered(&[], None, true), Some(none));
        assert_eq!(unanswered(&[], None, false), None);
        let mut messages = vec![kickoff.clone()];
        let shown = unanswered(&messages, Some(&about), false);
        assert_eq!(shown.and_then(|s| s.kickoff), Some(kickoff.text.as_str()));
        messages.push(said(false, "Hello, I am Scout."));
        assert_eq!(unanswered(&messages, Some(&about), true), None);
        let typed = [kickoff, said(true, "wait")];
        assert_eq!(unanswered(&typed, Some(&about), true), None);
    }
}
