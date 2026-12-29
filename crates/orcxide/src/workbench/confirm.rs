//! The question asked before something is thrown away: what would be lost, and what can be done. Cancel comes first
//! and is chosen at the start, so that no key pressed by habit destroys anything.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::i18n::{tr, trf};

const CONTEXT: &str = "Confirm";

/// How many of a list are named; the rest are counted.
const NAMED: usize = 5;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(confirm, [Dismiss, Press, Following, Preceding]);
}
pub(super) use keys::Dismiss;
use keys::{Following, Preceding, Press};

/// Escape cancels, Tab and the arrows move between the buttons, Return and Space press the chosen one.
pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(super::automations::EDITOR_CONTEXT)),
        KeyBinding::new("enter", Press, Some(CONTEXT)),
        KeyBinding::new("space", Press, Some(CONTEXT)),
        KeyBinding::new("tab", Following, Some(CONTEXT)),
        KeyBinding::new("right", Following, Some(CONTEXT)),
        KeyBinding::new("shift-tab", Preceding, Some(CONTEXT)),
        KeyBinding::new("left", Preceding, Some(CONTEXT)),
    ]);
}

type Run = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// An answer other than to cancel.
#[derive(Clone)]
pub(super) struct Choice {
    id: &'static str,
    label: &'static str,
    /// What the button says in place of `label`, where that names a number.
    said: Option<String>,
    /// Something is lost by it.
    destructive: bool,
    /// Offered beside the answer that was asked for: drawn as an outline, as Cancel is.
    aside: bool,
    run: Run,
}

impl Choice {
    /// Do what the button does, where it is not asked about.
    pub(super) fn run_unasked(
        &self,
        workbench: &mut Workbench,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        (self.run)(workbench, window, cx);
    }

    pub(super) fn new(
        id: &'static str,
        label: &'static str,
        destructive: bool,
        run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) -> Self {
        Self {
            id,
            label,
            said: None,
            destructive,
            aside: false,
            run: Rc::new(run),
        }
    }

    pub(super) const fn aside(mut self) -> Self {
        self.aside = true;
        self
    }

    pub(super) fn saying(mut self, said: Option<String>) -> Self {
        self.said = said;
        self
    }
}

/// A line of the question.
#[derive(Debug, Clone)]
pub(super) enum Line {
    Text(String),
    /// Names what the lines after it are about.
    Heading(String),
    /// Of what is lost.
    Warning(String),
    /// One of a list under the line before.
    Item(String),
}

/// The lines for a list of what is lost: how many under `heading`, which has a `{}` for that, and the first of them.
pub(super) fn listed(heading: &'static str, items: &[String]) -> Vec<Line> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![Line::Warning(trf(heading, &[&items.len().to_string()]))];
    lines.extend(items.iter().take(NAMED).cloned().map(Line::Item));
    if items.len() > NAMED {
        lines.push(Line::Item(trf(
            "and {} more",
            &[&(items.len() - NAMED).to_string()],
        )));
    }
    lines
}

/// What is waiting for an answer.
pub(super) struct Confirmation {
    pub(super) title: String,
    pub(super) lines: Vec<Line>,
    choices: Vec<Choice>,
    /// The choices wait until it is known what they would lose.
    pub(super) waiting: bool,
    /// Tells it apart from one asked before it.
    pub(super) ticket: u64,
    /// The chosen button; 0 is to cancel.
    chosen: usize,
    focus: FocusHandle,
    /// Where the keys go back to when it is cancelled, other than to the middle of the window.
    back: Option<FocusHandle>,
    /// What the button that changes nothing says.
    cancel: &'static str,
    /// The setting that says whether to ask this, and whether "Don't ask again" is ticked.
    skip: Option<(&'static str, bool)>,
    /// A box that widens what an answer does: what it says, and whether it is ticked, which the answer reads.
    option: Option<(String, Rc<Cell<bool>>)>,
}

impl Confirmation {
    pub(super) fn new(
        title: String,
        lines: Vec<Line>,
        choices: Vec<Choice>,
        ticket: u64,
        cx: &Context<Workbench>,
    ) -> Self {
        Self {
            title,
            lines,
            choices,
            waiting: false,
            ticket,
            chosen: 0,
            focus: cx.focus_handle(),
            back: None,
            cancel: "Cancel",
            skip: None,
            option: None,
        }
    }

    /// Name the button that changes nothing otherwise than "Cancel".
    pub(super) const fn cancel_named(mut self, name: &'static str) -> Self {
        self.cancel = name;
        self
    }

    /// Have the first answer chosen at the start in place of Cancel: where Orca gives its button the focus.
    pub(super) const fn answer_first(mut self) -> Self {
        self.chosen = 1;
        self
    }

    /// Offer not to be asked this again: an answer given with the box ticked turns `setting` off.
    pub(super) const fn skippable(mut self, setting: &'static str) -> Self {
        self.skip = Some((setting, false));
        self
    }

    /// The answers that are drawn as an outline.
    #[cfg(test)]
    pub(super) fn asides(&self) -> Vec<&'static str> {
        let asides = self.choices.iter().filter(|choice| choice.aside);
        asides.map(|choice| choice.id).collect()
    }

    /// Offer to do more than the answer alone does, when the box is ticked.
    pub(super) fn with_option(mut self, label: String, ticked: Rc<Cell<bool>>) -> Self {
        self.option = Some((label, ticked));
        self
    }

    /// Say what would be lost, now that it is known, and offer the answers.
    pub(super) fn answerable(&mut self, lines: Vec<Line>, choices: Vec<Choice>) {
        self.lines = lines;
        self.choices = choices;
        self.waiting = false;
    }

    /// How many things the keys move between: the buttons, and the boxes there are.
    fn stops(&self) -> usize {
        self.choices.len()
            + 1
            + usize::from(self.option.is_some())
            + usize::from(self.skip.is_some())
    }

    /// Give the keys back to what had them when it is cancelled.
    pub(super) fn back_to(mut self, focus: FocusHandle) -> Self {
        self.back = Some(focus);
        self
    }
}

impl Workbench {
    /// Ask it over the window, in place of what was asked before.
    pub(super) fn ask_confirmation(
        &mut self,
        confirmation: Confirmation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirmation = Some(confirmation);
        self.focus_active(window, cx);
    }

    /// Give the keys to the question, when there is one.
    pub(super) fn focus_confirmation(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(confirmation) = &self.confirmation else {
            return self.focus_hand_off(window, cx);
        };
        confirmation.focus.focus(window, cx);
        true
    }

    fn cancel_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.confirmation.take().and_then(|asked| asked.back);
        self.focus_active(window, cx);
        if let Some(back) = back {
            back.focus(window, cx);
        }
    }

    /// Do what the button at `at` says; 0 is to cancel.
    fn answer_confirmation(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirmation) = &self.confirmation else {
            return;
        };
        if at == 0 {
            // To stay is also not to quit.
            self.tray.leaving = super::tray_icon::Leaving::No;
            self.cancel_confirmation(window, cx);
            return;
        }
        // The boxes come after the buttons.
        if at > confirmation.choices.len() {
            if at == confirmation.choices.len() + 1 && confirmation.option.is_some() {
                self.tick_option(cx);
            } else {
                self.tick_skip(cx);
            }
            return;
        }
        if confirmation.waiting {
            return;
        }
        let skip = confirmation.skip;
        let Some(choice) = confirmation.choices.get(at - 1) else {
            return;
        };
        let run = choice.run.clone();
        self.cancel_confirmation(window, cx);
        if let Some((setting, true)) = skip {
            self.stop_asking(setting);
        }
        run(self, window, cx);
    }

    fn tick_option(&self, cx: &mut Context<Self>) {
        if let Some((_, ticked)) = self.confirmation.as_ref().and_then(|c| c.option.as_ref()) {
            ticked.set(!ticked.get());
            cx.notify();
        }
    }

    fn option_view(confirmation: &Confirmation, cx: &Context<Self>) -> Option<Div> {
        let (label, ticked) = confirmation.option.as_ref()?;
        let chosen = confirmation.chosen == confirmation.choices.len() + 1;
        let outline = if chosen {
            cx.theme().foreground
        } else {
            cx.theme().transparent
        };
        let toggle = Checkbox::new("confirmation-option")
            .label(label.clone())
            .checked(ticked.get())
            .on_click(cx.listener(|this, _: &bool, _, cx| this.tick_option(cx)));
        Some(
            div()
                .debug_selector(|| "confirmation-option".to_owned())
                .border_1()
                .border_color(outline)
                .child(toggle),
        )
    }

    fn tick_skip(&mut self, cx: &mut Context<Self>) {
        let skip = self.confirmation.as_mut().and_then(|c| c.skip.as_mut());
        if let Some((_, ticked)) = skip {
            *ticked = !*ticked;
            cx.notify();
        }
    }

    fn step_choice(&mut self, step: usize, cx: &mut Context<Self>) {
        if let Some(confirmation) = &mut self.confirmation {
            let buttons = confirmation.stops();
            confirmation.chosen = (confirmation.chosen + step) % buttons;
            cx.notify();
        }
    }

    /// The title of the question, and its content.
    pub(super) fn confirmation_view(&self, cx: &Context<Self>) -> Option<(String, AnyElement)> {
        let confirmation = self.confirmation.as_ref()?;
        let theme = cx.theme();
        let lines = confirmation.lines.iter().map(|line| match line {
            Line::Text(text) => div().child(text.clone()),
            Line::Heading(text) => div()
                .pt_2()
                .font_weight(FontWeight::BOLD)
                .child(text.clone()),
            Line::Warning(text) => div().text_color(theme.danger).child(text.clone()),
            Line::Item(text) => div()
                .pl_3()
                .text_color(theme.muted_foreground)
                .child(text.clone()),
        });
        let button =
            |at: usize, id: &'static str, label: String, destructive: bool, aside: bool| {
                let waiting = at > 0 && confirmation.waiting;
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_2()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .border_color(theme.border)
                    .when(destructive, |button| {
                        button.bg(theme.danger).text_color(theme.danger_foreground)
                    })
                    // What was asked for, and keeps everything.
                    .when(at > 0 && !destructive && !aside, |button| {
                        button
                            .bg(theme.primary)
                            .text_color(theme.primary_foreground)
                    })
                    .when(confirmation.chosen == at, |button| {
                        button.border_color(theme.foreground)
                    })
                    .when(waiting, |button| button.opacity(0.4))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.answer_confirmation(at, window, cx);
                    }))
            };
        let cancel = tr(confirmation.cancel).to_owned();
        let buttons = std::iter::once(button(0, "cancel", cancel, false, false)).chain(
            confirmation.choices.iter().enumerate().map(|(at, c)| {
                let label = c.said.clone().unwrap_or_else(|| tr(c.label).to_owned());
                button(at + 1, c.id, label, c.destructive, c.aside)
            }),
        );
        let content = div()
            .key_context(CONTEXT)
            .track_focus(&confirmation.focus)
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                this.tray.leaving = super::tray_icon::Leaving::No;
                this.cancel_confirmation(window, cx);
            }))
            .on_action(cx.listener(|this, _: &Press, window, cx| {
                let at = this.confirmation.as_ref().map_or(0, |c| c.chosen);
                this.answer_confirmation(at, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Following, _, cx| this.step_choice(1, cx)))
            .on_action(cx.listener(|this, _: &Preceding, _, cx| {
                let count = this.confirmation.as_ref().map_or(1, Confirmation::stops);
                this.step_choice(count - 1, cx);
            }))
            .flex()
            .flex_col()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .id("confirmation-lines")
                    .debug_selector(|| "confirmation-lines".to_owned())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h_96()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(lines),
            )
            .children(Self::option_view(confirmation, cx))
            .children(Self::skip_view(confirmation, cx))
            // Long choices take a line of their own rather than push Cancel out of the dialog.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children(buttons),
            );
        Some((confirmation.title.clone(), content.into_any_element()))
    }

    fn skip_view(confirmation: &Confirmation, cx: &Context<Self>) -> Option<Div> {
        let (_, ticked) = confirmation.skip?;
        // It is the last stop.
        let chosen = confirmation.chosen == confirmation.stops() - 1
            && confirmation.chosen > confirmation.choices.len();
        let outline = if chosen {
            cx.theme().foreground
        } else {
            cx.theme().transparent
        };
        let toggle = Checkbox::new("confirmation-skip")
            .label(tr("Don't ask again"))
            .checked(ticked)
            .on_click(cx.listener(|this, _: &bool, _, cx| this.tick_skip(cx)));
        Some(
            div()
                .debug_selector(|| "confirmation-skip".to_owned())
                .border_1()
                .border_color(outline)
                .child(toggle),
        )
    }

    /// What the question says, for tests.
    #[cfg(test)]
    pub(super) fn asked(&self) -> Option<String> {
        let confirmation = self.confirmation.as_ref()?;
        let lines = confirmation.lines.iter().map(|line| match line {
            Line::Text(text) | Line::Heading(text) | Line::Warning(text) | Line::Item(text) => {
                text.as_str()
            }
        });
        let said: Vec<&str> = std::iter::once(confirmation.title.as_str())
            .chain(lines)
            .collect();
        Some(said.join("\n"))
    }
}
