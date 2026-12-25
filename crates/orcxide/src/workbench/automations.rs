//! The automations, as `orcxide automation` keeps them: what is due when, and how the last run ended.

mod runs;
#[cfg(test)]
mod tests;

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::page::nothing;
use super::tours::TourTarget;
use super::{Overlay, Workbench};
use crate::automations::{Automation, Outcome, Store};
use crate::cli::automation::run as command;
use crate::i18n::tr;

#[derive(Default)]
pub(super) struct Automations {
    /// Each with how its last run ended.
    list: Vec<(Automation, Option<&'static str>)>,
    said: Option<SharedString>,
    /// The runs of one of them, shown in place of the list.
    shown: Option<runs::Shown>,
}

const fn ended(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Started(_) => "started",
        Outcome::Skipped => "skipped",
        Outcome::Failed(_) => "failed",
        Outcome::Missed => "missed",
        Outcome::Asked => "asked",
    }
}

fn read(store: Option<&Store>) -> Result<Vec<(Automation, Option<&'static str>)>, String> {
    // In tests there is none unless they say where.
    let Some(store) = store else {
        return Ok(Vec::new());
    };
    let history = store.history()?;
    Ok(store
        .automations()?
        .into_iter()
        .map(|automation| {
            let last = history.runs.get(&automation.name);
            let last = last
                .and_then(|runs| runs.last())
                .map(|run| ended(&run.outcome));
            (automation, last)
        })
        .collect())
}

impl Workbench {
    pub(super) fn toggle_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Automations);
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay == Some(Overlay::Automations) {
            self.read_automations();
            self.automations.shown = None;
        }
    }

    fn read_automations(&mut self) {
        let shown = self.automations.shown.take();
        let shown = shown
            .and_then(|shown| runs::read(self.bots.automations.as_ref(), shown.name, None).ok());
        self.automations = match read(self.bots.automations.as_ref()) {
            Ok(list) => Automations {
                said: list
                    .is_empty()
                    .then(|| tr("None yet: make one with `orcxide automation add`").into()),
                list,
                shown: None,
            },
            Err(error) => Automations {
                list: Vec::new(),
                said: Some(error.into()),
                shown: None,
            },
        };
        self.automations.shown = shown;
    }

    /// Run `orcxide automation WHAT NAME` aside, and read the list again.
    pub(super) fn automation(
        what: &'static str,
        name: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let doing = cx.background_spawn(async move {
            let words = [what.to_owned(), name];
            command(Path::new("/"), &words, false, &mut Vec::new())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = doing.await;
            let _ = this.update(cx, |this, cx| {
                this.read_automations();
                this.read_bot_page(cx);
                if let Err(error) = done {
                    this.automations.said = Some(error.into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn automations_view(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let rows =
            self.automations
                .list
                .iter()
                .enumerate()
                .map(|(index, (automation, last))| {
                    let when = automation
                        .on
                        .map_or_else(|| automation.schedule.clone(), |on| format!("on {on:?}"));
                    let button = |id: (&'static str, usize), label: &'static str| {
                        div().id(id).px_2().cursor_pointer().child(label)
                    };
                    let (run, remove) = (automation.name.clone(), automation.name.clone());
                    let history = automation.name.clone();
                    div()
                        .flex()
                        .gap_3()
                        .whitespace_nowrap()
                        .child(automation.name.clone())
                        .child(div().text_color(muted).child(when))
                        .child(div().text_color(muted).child(automation.agent.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(automation.prompt.clone()),
                        )
                        .children(last.map(|last| div().text_color(muted).child(tr(last))))
                        .child(
                            button(("automation-runs", index), tr("Runs"))
                                .relative()
                                .children(
                                    (index == 0)
                                        .then(|| self.tour_anchor(TourTarget::AutomationRuns)),
                                )
                                .debug_selector(move || format!("automation-runs-{index}"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_runs(history.clone(), None, cx);
                                })),
                        )
                        .child(button(("automation-run", index), tr("Run now")).on_click(
                            cx.listener(move |_, _, window, cx| {
                                Self::automation("run", run.clone(), window, cx);
                            }),
                        ))
                        .child(button(("automation-remove", index), tr("Remove")).on_click(
                            cx.listener(move |_, _, window, cx| {
                                Self::automation("remove", remove.clone(), window, cx);
                            }),
                        ))
                });
        let shown = self.automations.shown.as_ref();
        let list = shown.is_none();
        let content = div()
            .id("automations")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .text_sm()
            .overflow_y_scroll()
            .children(list.then(|| {
                Self::page_heading(tr("Automations"), self.automations.list.len(), cx)
                    .relative()
                    .child(self.tour_anchor(TourTarget::AutomationsHeading))
            }))
            .children(self.automations.said.clone().map(|said| nothing(said, cx)));
        match shown {
            Some(shown) => content.child(Self::runs_view(shown, cx)),
            None => content.children(rows),
        }
        .into_any_element()
    }
}
