//! A question of the agent with its choices, answered in the chat.

use crate::workbench::agent_input::{ANSWER_NOT_SENT, Kept};
use std::fs;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Answer, Question, Stroke, claude_strokes, codex_strokes, is_answered, questions_of,
};

use super::Workbench;
use super::composer::Written;
use crate::hidden_characters;
use crate::i18n::tr;
use crate::status::{Status, question_file};

/// Between the keys of an answer, for the selector of the agent to draw.
const BETWEEN_STEPS: Duration = Duration::from_millis(1000);
/// Longer words of the user are pasted rather than typed.
const TYPED: usize = 500;

/// What the agent asks, and what is chosen so far.
pub(super) struct Asked {
    pub(super) questions: Vec<Question>,
    pub(super) answers: Vec<Answer>,
    /// A field for words of the user, for each question.
    others: Vec<Entity<InputState>>,
    _cleaning: Vec<Subscription>,
    /// The answer is on its way: the question is not shown again.
    pub(super) sent: bool,
    /// Folded away to a strip, so that what it is about can be read.
    folded: bool,
}

impl Workbench {
    /// Look for a question of the agent of the chat.
    pub(super) fn read_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_approval(cx);
        self.follow_instead(window, cx);
        let Some(chat) = &self.chat else {
            return;
        };
        // What a structured chat asks is told beside its status, whichever agent it is.
        let structured = crate::structured::marker(&chat.status_file).exists();
        let questions = if chat.kind() == "codex" && !structured {
            chat.codex_asks.clone()
        } else if Status::read(&chat.status_file) == Some(Status::Waiting) {
            fs::read(question_file(&chat.status_file))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .map_or_default(|input| questions_of(&input))
        } else {
            Vec::new()
        };
        if chat.asked.as_ref().map_or(&[][..], |a| &a.questions[..]) == questions {
            return;
        }
        let asked = (!questions.is_empty()).then(|| {
            let others: Vec<Entity<InputState>> = questions
                .iter()
                .map(|_| {
                    cx.new(|cx| InputState::new(window, cx).placeholder(tr("Type your answer")))
                })
                .collect();
            let cleaning = others
                .iter()
                .map(|other| Self::clean_answer(other, window, cx))
                .collect();
            Asked {
                answers: vec![Answer::default(); questions.len()],
                others,
                _cleaning: cleaning,
                questions,
                sent: false,
                folded: false,
            }
        });
        if let Some(chat) = &mut self.chat {
            chat.asked = asked;
        }
        cx.notify();
    }

    /// Fold the question away, or open it again. Nothing is told to the agent.
    fn fold_question(&mut self, cx: &mut Context<Self>) {
        if let Some(asked) = self.asked_mut() {
            asked.folded = !asked.folded;
            cx.notify();
        }
    }

    /// The button that folds the question, or opens it.
    fn fold_button(folded: bool, cx: &Context<Self>) -> Button {
        let (icon, name) = if folded {
            (IconName::ChevronUp, tr("Expand"))
        } else {
            (IconName::ChevronDown, tr("Collapse"))
        };
        Button::new("fold-question")
            .debug_selector(|| "fold-question".to_owned())
            .ghost()
            .xsmall()
            .icon(icon)
            .tooltip(name)
            .on_click(cx.listener(|this, _, _, cx| this.fold_question(cx)))
    }

    /// Take the hidden characters out of what is put into the field of an answer, and say it by the field of the
    /// chat.
    fn clean_answer(
        other: &Entity<InputState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let mut held = String::new();
        cx.subscribe_in(other, window, move |this, other, event, window, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let value = other.read(cx).value();
            if let Some(edit) = hidden_characters::strip_edit(&held, &value) {
                if let Some(chat) = &mut this.chat {
                    chat.composer.report_hidden(Some(edit.removed));
                }
                other.update(cx, |input, cx| {
                    input.set_selected_range(edit.start..edit.until, cx);
                    input.replace(edit.kept, window, cx);
                });
                cx.notify();
            }
            held = other.read(cx).value().to_string();
        })
    }

    fn asked_mut(&mut self) -> Option<&mut Asked> {
        self.chat.as_mut().and_then(|chat| chat.asked.as_mut())
    }

    /// Take the choice `choice` of the question `at`, or give it back where several can be chosen.
    pub(super) fn choose_answer(&mut self, at: usize, choice: usize, cx: &mut Context<Self>) {
        let Some(asked) = self.asked_mut() else {
            return;
        };
        let (Some(question), Some(answer)) = (asked.questions.get(at), asked.answers.get_mut(at))
        else {
            return;
        };
        match answer.chosen.iter().position(|&c| c == choice) {
            Some(place) => {
                answer.chosen.remove(place);
            }
            None if question.several => {
                answer.chosen.push(choice);
                answer.chosen.sort_unstable();
            }
            None => answer.chosen = vec![choice],
        }
        cx.notify();
    }

    /// Turn down what a structured chat asks.
    fn dismiss_question(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let (pane, kind) = (chat.pane, chat.kind().to_owned());
        let Some(asked) = chat.asked.as_mut().filter(|a| !a.sent) else {
            return;
        };
        asked.sent = true;
        let order = serde_json::to_string(&crate::structured::Order::Dismiss).unwrap_or_default();
        let keys = Written::Keys(crate::acp::input::told(&order));
        self.write_to(pane, &kind, vec![(Duration::ZERO, keys)], Kept::Answer, cx);
        cx.notify();
    }

    /// Give the answer with the keys that the selector of the agent takes.
    pub(super) fn submit_answer(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let (pane, kind) = (chat.pane, chat.kind().to_owned());
        let codex = kind == "codex";
        if !self.agent_reads(pane, Some(&kind), cx) {
            self.say_not_sent(pane, ANSWER_NOT_SENT, cx);
            return;
        }
        let Some(chat) = &mut self.chat else {
            return;
        };
        let Some(asked) = chat.asked.as_mut().filter(|a| !a.sent) else {
            return;
        };
        for (answer, other) in asked.answers.iter_mut().zip(&asked.others) {
            answer.other = other.read(cx).value().to_string();
        }
        if !is_answered(&asked.answers) {
            return;
        }
        // The client of a structured chat takes what was chosen as it is.
        let told = crate::structured::marker(&chat.status_file)
            .exists()
            .then(|| {
                let chosen = asked
                    .answers
                    .iter()
                    .map(|answer| crate::structured::Answered {
                        chosen: answer.chosen.clone(),
                        other: answer.other.clone(),
                    });
                serde_json::to_string(&chosen.collect::<Vec<_>>()).unwrap_or_default()
            });
        if let Some(told) = told {
            asked.sent = true;
            let keys = Written::Keys(crate::acp::input::told(&told));
            self.write_to(pane, &kind, vec![(Duration::ZERO, keys)], Kept::Answer, cx);
            cx.notify();
            return;
        }
        let strokes = if codex {
            codex_strokes(&asked.questions, &asked.answers)
        } else {
            claude_strokes(&asked.questions, &asked.answers)
        };
        asked.sent = true;
        let writes = strokes
            .into_iter()
            .enumerate()
            .map(|(at, stroke)| {
                let wait = if at == 0 {
                    Duration::ZERO
                } else {
                    BETWEEN_STEPS
                };
                let written = match stroke {
                    Stroke::Keys(keys) => Written::Keys(keys),
                    Stroke::Text(text) if text.len() > TYPED || text.contains('\n') => {
                        Written::Paste(text)
                    }
                    Stroke::Text(text) => {
                        Written::Keys(text.replace(char::is_control, " ").into_bytes())
                    }
                };
                (wait, written)
            })
            .collect();
        self.write_to(pane, &kind, writes, Kept::Answer, cx);
        cx.notify();
    }

    /// One question with its choices and the field for words of the user.
    fn question_row(asked: &Asked, at: usize, question: &Question, cx: &Context<Self>) -> Div {
        let choices = question
            .choices
            .iter()
            .enumerate()
            .map(|(choice, (label, about))| {
                let chosen = asked.answers[at].chosen.contains(&choice);
                let icon = if chosen {
                    IconName::Check
                } else if question.several {
                    IconName::Square
                } else {
                    IconName::Circle
                };
                div()
                    .id(("answer", at * 100 + choice))
                    .debug_selector(move || format!("answer-{at}-{choice}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .when(chosen, |row| row.bg(cx.theme().accent))
                    .child(Icon::new(icon).size_3())
                    .child(label.clone())
                    .child(div().min_w_0().truncate().opacity(0.6).child(about.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_answer(at, choice, cx);
                    }))
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(!question.header.is_empty(), |one| {
                one.child(div().opacity(0.6).child(question.header.clone()))
            })
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(question.text.clone()),
            )
            .children(choices)
            .child(Input::new(&asked.others[at]).small())
    }

    /// The questions with their choices, while they wait for an answer.
    pub(super) fn question_view(
        &self,
        asked: &Asked,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if asked.sent {
            return None;
        }
        let shown = if asked.folded {
            &[][..]
        } else {
            &asked.questions[..]
        };
        let questions = shown
            .iter()
            .enumerate()
            .map(|(at, question)| Self::question_row(asked, at, question, cx));
        let written = asked
            .others
            .iter()
            .any(|other| !other.read(cx).value().trim().is_empty());
        // Over the protocol a question can be turned down without stopping the turn, as with Orca's close button.
        let structured = self
            .chat
            .as_ref()
            .is_some_and(|chat| crate::structured::marker(&chat.status_file).exists());
        let dismiss = structured.then(|| {
            Button::new("dismiss-question")
                .debug_selector(|| "dismiss-question".to_owned())
                .ghost()
                .small()
                .label(tr("Cancel"))
                .on_click(cx.listener(|this, _, _, cx| this.dismiss_question(cx)))
        });
        // Folded, the first question stands for them all.
        let first = asked
            .questions
            .first()
            .map(|question| question.text.clone());
        let head = div()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .when(asked.folded, |head| {
                head.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::BOLD)
                        .children(first),
                )
            })
            .child(Self::fold_button(asked.folded, cx));
        Some(
            div()
                .id("question")
                .flex_none()
                .max_h(relative(0.6))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .p_2()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .child(head)
                .children(questions)
                .when(!asked.folded, |card| {
                    card.child(
                        div().flex().justify_end().gap_2().children(dismiss).child(
                            Button::new("submit-answer")
                                .debug_selector(|| "submit-answer".to_owned())
                                .primary()
                                .small()
                                .label(tr("Submit"))
                                .disabled(!written && !is_answered(&asked.answers))
                                .on_click(cx.listener(|this, _, _, cx| this.submit_answer(cx))),
                        ),
                    )
                }),
        )
    }
}
