//! The automations, as `orcxide automation` keeps them: what is due when, and how the last run ended.

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::page::nothing;
use super::{Overlay, Workbench};
use crate::automations::{Automation, Outcome};
use crate::cli::automation::{run as command, store};
use crate::i18n::tr;

#[derive(Default)]
pub(super) struct Automations {
    /// Each with how its last run ended.
    list: Vec<(Automation, Option<&'static str>)>,
    said: Option<SharedString>,
}

const fn ended(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Started(_) => "started",
        Outcome::Skipped => "skipped",
        Outcome::Failed(_) => "failed",
        Outcome::Missed => "missed",
    }
}

fn read() -> Result<Vec<(Automation, Option<&'static str>)>, String> {
    // In tests those of whoever runs them are not looked at.
    if cfg!(test) {
        return Ok(Vec::new());
    }
    let store = store()?;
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
        }
    }

    fn read_automations(&mut self) {
        self.automations = match read() {
            Ok(list) => Automations {
                said: list
                    .is_empty()
                    .then(|| tr("None yet: make one with `orcxide automation add`").into()),
                list,
            },
            Err(error) => Automations {
                list: Vec::new(),
                said: Some(error.into()),
            },
        };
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
        div()
            .id("automations")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .text_sm()
            .overflow_y_scroll()
            .child(Self::page_heading(
                tr("Automations"),
                self.automations.list.len(),
                cx,
            ))
            .children(self.automations.said.clone().map(|said| nothing(said, cx)))
            .children(rows)
            .into_any_element()
    }
}
