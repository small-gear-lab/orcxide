//! The list of models that is searched by typing, behind the button that names the model in use.
//!
//! The matching is ported from Orca:
//! `src/shared/native-chat/input/session-options/native-chat-model-search.ts` at commit 4215ecffe.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::tr;
use crate::workbench::Workbench;

/// What a text is matched by. Spaces, dashes, slashes, dots and colons read alike, so that "gpt5" finds "gpt-5";
/// between two digits they stay one mark, so that "4.5" finds "4-5" but "5.1" does not join "4-20250514".
fn normalized(text: &str) -> String {
    let separator = |c: char| c.is_whitespace() || "-_/.:".contains(c);
    let mut out = String::new();
    let mut separated = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        if separator(c) {
            separated = true;
            continue;
        }
        if separated && c.is_ascii_digit() && out.ends_with(|c: char| c.is_ascii_digit()) {
            out.push('\u{1}');
        }
        separated = false;
        out.push(c);
    }
    out
}

/// One model that is offered.
#[derive(Debug, Clone)]
pub(super) struct Model {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) about: Option<&'static str>,
}

/// The places in `models` of those that hold every word of `query`; all of them for an empty one.
fn matching(models: &[Model], query: &str) -> Vec<usize> {
    // Words are split on spaces only, so that "gpt-5.5" stays one and never matches gpt-5.6.
    let terms: Vec<String> = query
        .split_whitespace()
        .map(normalized)
        .filter(|term| !term.is_empty())
        .collect();
    let holds = |model: &Model| {
        // Each field alone, so that a word never matches across two.
        let about = model.about.map_or_default(tr);
        let fields = [&model.id, &model.name, about].map(normalized);
        terms
            .iter()
            .all(|term| fields.iter().any(|field| field.contains(term.as_str())))
    };
    let all = models.iter().enumerate();
    all.filter_map(|(at, model)| holds(model).then_some(at))
        .collect()
}

type Pick = Rc<dyn Fn(&mut Workbench, &str, &mut Context<Workbench>)>;
type Choose = Rc<dyn Fn(&str, &mut App)>;

/// The button of the model, and the list that it opens.
#[derive(IntoElement)]
pub(super) struct ModelPicker {
    pub(super) button: Button,
    /// The button is at rest: it opens nothing.
    pub(super) idle: bool,
    pub(super) models: Vec<Model>,
    pub(super) current: Option<String>,
    pub(super) workbench: WeakEntity<Workbench>,
    pub(super) pick: Pick,
}

/// What the open list holds between two drawings.
struct Listed {
    open: bool,
    input: Entity<InputState>,
    highlighted: usize,
    _typed: Subscription,
}

impl RenderOnce for ModelPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self.idle {
            return self.button.into_any_element();
        }
        let state = window.use_keyed_state("model-picker", cx, |window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search models…")));
            let typed = cx.subscribe(&input, |listed: &mut Listed, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    listed.highlighted = 0;
                    cx.notify();
                }
            });
            Listed {
                open: false,
                input,
                highlighted: 0,
                _typed: typed,
            }
        });
        let (open, input) = {
            let listed = state.read(cx);
            (listed.open, listed.input.clone())
        };
        let Self {
            button,
            models,
            current,
            workbench,
            pick,
            ..
        } = self;
        let opened = state.clone();
        let choice = (workbench, pick);
        Popover::new("model-picker")
            .trigger(button)
            .open(open)
            .on_open_change(move |open, window, cx| {
                let open = *open;
                opened.update(cx, |listed, cx| {
                    listed.open = open;
                    listed.highlighted = 0;
                    listed.input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                        if open {
                            input.focus(window, cx);
                        }
                    });
                    cx.notify();
                });
            })
            .content(move |_, _, cx| {
                opened_list(
                    &state,
                    &input,
                    &models,
                    current.as_deref(),
                    choice.clone(),
                    cx,
                )
            })
            .into_any_element()
    }
}

/// How a row of the list is shown.
#[derive(Clone, Copy)]
struct Marks {
    chosen: bool,
    highlighted: bool,
    hover: Hsla,
}

fn model_row(model: &Model, at: usize, marks: Marks, choose: Choose) -> Stateful<Div> {
    let id = model.id.clone();
    let said = model.about.map_or_else(
        || model.name.clone(),
        |about| format!("{} — {}", model.name, tr(about)),
    );
    let Marks {
        chosen,
        highlighted,
        hover,
    } = marks;
    let mark = if chosen { "\u{2713}" } else { "" };
    div()
        .id(("model-row", at))
        .debug_selector(move || format!("model-row-{at}"))
        .flex()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .when(highlighted, |row| row.bg(hover))
        .hover(move |row| row.bg(hover))
        .child(div().w_3().flex_none().child(mark))
        .child(said)
        .on_click(move |_, _, cx| choose(&id, cx))
}

/// The field that searches and the models that are left.
fn opened_list(
    state: &Entity<Listed>,
    input: &Entity<InputState>,
    models: &[Model],
    current: Option<&str>,
    choice: (WeakEntity<Workbench>, Pick),
    cx: &App,
) -> Div {
    let found = matching(models, &input.read(cx).value());
    let highlighted = state
        .read(cx)
        .highlighted
        .min(found.len().saturating_sub(1));
    let choose: Choose = {
        let (state, (workbench, pick)) = (state.clone(), choice);
        Rc::new(move |id, cx| {
            state.update(cx, |listed, cx| {
                listed.open = false;
                cx.notify();
            });
            let _ = workbench.update(cx, |this, cx| pick(this, id, cx));
        })
    };
    let first = found.get(highlighted).map(|&at| models[at].id.clone());
    let count = found.len();
    let step = |by: usize| {
        let state = state.clone();
        move |cx: &mut App| {
            state.update(cx, |listed, cx| {
                if count > 0 {
                    listed.highlighted = (highlighted + by) % count;
                    cx.notify();
                }
            });
            cx.stop_propagation();
        }
    };
    let (up, down) = (step(count.saturating_sub(1)), step(1));
    let entered = choose.clone();
    let (hover, muted) = (cx.theme().accent, cx.theme().muted_foreground);
    let mut list = div()
        .id("model-picker-list")
        .max_h(px(233.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    if found.is_empty() {
        let none = tr("No models match your search.");
        list = list.child(div().px_2().py_1().text_color(muted).child(none));
    }
    for (row, at) in found.into_iter().enumerate() {
        let chosen = current == Some(models[at].id.as_str());
        let marks = Marks {
            chosen,
            highlighted: row == highlighted,
            hover,
        };
        list = list.child(model_row(&models[at], at, marks, choose.clone()));
    }
    div()
        .w(px(320.))
        .flex()
        .flex_col()
        .gap_1()
        .capture_action(move |_: &MoveUp, _, cx| up(cx))
        .capture_action(move |_: &MoveDown, _, cx| down(cx))
        .capture_action(move |_: &Enter, _, cx| {
            if let Some(id) = &first {
                entered(id, cx);
            }
            cx.stop_propagation();
        })
        .child(Input::new(input))
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::{Model, matching};

    #[test]
    fn separators_read_alike_and_every_word_is_wanted() {
        let model = |id: &str, name: &str| Model {
            id: id.to_owned(),
            name: name.to_owned(),
            about: None,
        };
        let models = [
            model("openai/gpt-5.5", "GPT-5.5"),
            model("openai/gpt-5.6", "GPT-5.6"),
            model("claude-sonnet-4-5", "Sonnet 4.5"),
            model("claude-4-20250514", "Old"),
        ];
        assert_eq!(matching(&models, ""), [0, 1, 2, 3]);
        assert_eq!(matching(&models, "gpt5"), [0, 1]);
        assert_eq!(matching(&models, "gpt-5.5"), [0]);
        assert_eq!(matching(&models, "4.5"), [2]);
        assert_eq!(matching(&models, "openai 5.6"), [1]);
        assert_eq!(matching(&models, "/"), [0, 1, 2, 3]);
        assert_eq!(matching(&models, "nothing"), Vec::<usize>::new());
    }
}
