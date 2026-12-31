//! The list of models that is searched by typing, behind the button that names the model in use.
//!
//! The matching is ported from Orca:
//! `src/shared/native-chat/input/session-options/native-chat-model-search.ts` at commit 4215ecffe.
//! Folding older models under "More models" is ported from `modelPickerSections` in
//! `src/shared/agent-session/options/model-catalog/legacy-agent-models.ts` and from
//! `src/renderer/src/components/agent/AgentPickerLegacyModelsToggle.tsx` at commit 2f0351315a94.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Fold, model_family};

use super::model_needs;
use crate::i18n::{tr, trf};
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
    pub(super) fold: Fold,
}

/// The places in `models` of those that hold every word of `query`; all of them for an empty one.
pub(super) fn matching(models: &[Model], query: &str) -> Vec<usize> {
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

/// A row of the open list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The model at this place.
    Model(usize),
    /// Shows or puts away the folded models, of which there are this many.
    More(usize),
}

/// The rows for `query`: without one the folded models stand under a row that shows them, and a hidden one only when
/// it is in use; a search finds them all, the folded ones last. `expanded` is what the user chose; until then the
/// section is open when the model in use is in it.
fn lines(
    models: &[Model],
    query: &str,
    current: Option<&str>,
    expanded: Option<bool>,
) -> (Vec<Line>, bool) {
    let found = matching(models, query);
    let searching = !query.trim().is_empty();
    let used = |at: usize| current == Some(models[at].id.as_str());
    let (mut legacy, rest): (Vec<usize>, Vec<usize>) = found
        .into_iter()
        .filter(|&at| searching || models[at].fold != Fold::Hidden || used(at))
        .partition(|&at| models[at].fold == Fold::Legacy);
    let expanded = expanded.unwrap_or_else(|| legacy.iter().any(|&at| used(at)));
    let mut lines: Vec<Line> = rest.iter().copied().map(Line::Model).collect();
    if searching {
        lines.extend(legacy.into_iter().map(Line::Model));
    } else if !legacy.is_empty() {
        lines.push(Line::More(legacy.len()));
        if expanded {
            // Each family together, in the order of the families above.
            let mut families: Vec<Option<String>> = Vec::new();
            for &at in rest.iter().chain(&legacy) {
                let family = model_family(&models[at].id);
                if !families.contains(&family) {
                    families.push(family);
                }
            }
            legacy.sort_by_key(|&at| {
                let family = model_family(&models[at].id);
                families.iter().position(|known| *known == family)
            });
            lines.extend(legacy.into_iter().map(Line::Model));
        }
    }
    (lines, expanded)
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
    /// The agent whose command line may be too old for some model.
    pub(super) agent: Option<&'static str>,
}

/// What the open list holds between two drawings.
struct Listed {
    open: bool,
    input: Entity<InputState>,
    highlighted: usize,
    /// Whether the folded models are shown, once the user has said.
    expanded: Option<bool>,
    /// The command that updates the command line was copied.
    copied: bool,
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
                expanded: None,
                copied: false,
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
                    listed.expanded = None;
                    listed.copied = false;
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
                    self.agent,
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

/// The row under which the folded models stand.
fn more_row(
    total: usize,
    expanded: bool,
    marks: Marks,
    toggle: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    let said = if expanded {
        tr("Fewer models").to_owned()
    } else {
        trf("More models ({})", &[&total.to_string()])
    };
    let hover = marks.hover;
    div()
        .id("model-more")
        .debug_selector(|| "model-more".to_owned())
        .flex()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .when(marks.highlighted, |row| row.bg(hover))
        .hover(move |row| row.bg(hover))
        .child(div().w_3().flex_none())
        .child(said)
        .on_click(move |_, _, cx| toggle(cx))
}

/// The field that searches and the models that are left.
fn opened_list(
    state: &Entity<Listed>,
    input: &Entity<InputState>,
    models: &[Model],
    current: Option<&str>,
    (workbench, pick): (WeakEntity<Workbench>, Pick),
    agent: Option<&'static str>,
    cx: &App,
) -> Div {
    let listed = state.read(cx);
    let (found, expanded) = lines(models, &input.read(cx).value(), current, listed.expanded);
    let highlighted = listed.highlighted.min(found.len().saturating_sub(1));
    let choose: Choose = {
        let (state, workbench) = (state.clone(), workbench.clone());
        Rc::new(move |id, cx| {
            state.update(cx, |listed, cx| {
                listed.open = false;
                cx.notify();
            });
            let _ = workbench.update(cx, |this, cx| pick(this, id, cx));
        })
    };
    let toggle = {
        let state = state.clone();
        move |cx: &mut App| {
            state.update(cx, |listed, cx| {
                listed.expanded = Some(!expanded);
                cx.notify();
            });
        }
    };
    let first = found.get(highlighted).map(|&line| match line {
        Line::Model(at) => Some(models[at].id.clone()),
        Line::More(_) => None,
    });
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
    let (entered, toggled) = (choose.clone(), toggle.clone());
    let (hover, muted) = (cx.theme().accent, cx.theme().muted_foreground);
    let mut list = div()
        .id("model-picker-list")
        .max_h(px(233.))
        .overflow_y_scroll()
        .flex()
        .flex_col();
    if let Some(agent) = agent {
        let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
        let copying = state.clone();
        let on_copy: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
            copying.update(cx, |listed, cx| {
                listed.copied = true;
                cx.notify();
            });
        });
        let query = input.read(cx).value();
        let copied = (listed.copied, on_copy);
        list = list.children(model_needs::section(
            agent,
            &workbench,
            (&ids, &query),
            copied,
            cx,
        ));
    }
    if found.is_empty() {
        let none = tr("No models match your search.");
        list = list.child(div().px_2().py_1().text_color(muted).child(none));
    }
    for (row, line) in found.into_iter().enumerate() {
        let chosen = matches!(line, Line::Model(at) if current == Some(models[at].id.as_str()));
        let marks = Marks {
            chosen,
            highlighted: row == highlighted,
            hover,
        };
        list = list.child(match line {
            Line::Model(at) => model_row(&models[at], at, marks, choose.clone()),
            Line::More(total) => more_row(total, expanded, marks, toggle.clone()),
        });
    }
    div()
        .w(px(320.))
        .flex()
        .flex_col()
        .gap_1()
        .capture_action(move |_: &MoveUp, _, cx| up(cx))
        .capture_action(move |_: &MoveDown, _, cx| down(cx))
        .capture_action(move |_: &Enter, _, cx| {
            match &first {
                Some(Some(id)) => entered(id, cx),
                Some(None) => toggled(cx),
                None => {}
            }
            cx.stop_propagation();
        })
        .child(Input::new(input))
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::{Line, Model, lines, matching};
    use orcxide_core::Fold;

    #[test]
    fn separators_read_alike_and_every_word_is_wanted() {
        let model = |id: &str, name: &str| Model {
            id: id.to_owned(),
            name: name.to_owned(),
            about: None,
            fold: Fold::No,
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

    #[test]
    fn older_models_stand_under_more_models_until_they_are_asked_for() {
        let model = |id: &str, fold| Model {
            id: id.to_owned(),
            name: id.to_owned(),
            about: None,
            fold,
        };
        let models = [
            model("claude-opus-4-8", Fold::Legacy),
            model("claude-opus-5-5", Fold::No),
            model("opus", Fold::Hidden),
        ];
        let at = Line::Model;
        let folded = lines(&models, "", None, None);
        assert_eq!(folded, (vec![at(1), Line::More(1)], false));
        let asked = lines(&models, "", None, Some(true));
        assert_eq!(asked, (vec![at(1), Line::More(1), at(0)], true));
        // One in use opens the section, and a hidden one in use is listed.
        let in_use = lines(&models, "", Some("claude-opus-4-8"), None);
        assert!(in_use.1);
        let hidden = lines(&models, "", Some("opus"), None);
        assert_eq!(hidden.0, vec![at(1), at(2), Line::More(1)]);
        // A search finds them all.
        assert_eq!(
            lines(&models, "opus", None, None).0,
            vec![at(1), at(2), at(0)]
        );
    }
}
