// The run history of an automation, the page of one run, and what they say follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/automations/runs/AutomationRunHistory.tsx
//   src/renderer/src/components/automations/runs/AutomationRunDetailsPage.tsx
//   src/renderer/src/components/automations/automation-page-parts.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of one automation, the newest first, and what one of them printed.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::Workbench;
use crate::automations::{Cause, Ended, Outcome, Run, Store};
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::page::nothing;

/// The runs that are shown in place of the list.
pub(super) struct Shown {
    pub(super) name: String,
    /// The newest first.
    runs: Vec<Run>,
    /// The run that is opened, and what it printed.
    opened: Option<(Run, Option<SharedString>)>,
}

/// The runs of `name`, with the one of `opened` opened when it is still there.
pub(super) fn read(
    store: Option<&Store>,
    name: String,
    opened: Option<&Run>,
) -> Result<Shown, String> {
    let mut runs = match store {
        Some(store) => store.history()?.runs.remove(&name).unwrap_or_default(),
        None => Vec::new(),
    };
    runs.reverse();
    // A run of before has no name of its own, and is told by its time.
    let opened = opened.and_then(|wanted| {
        let same = |run: &&Run| run.id == wanted.id && run.at == wanted.at;
        let run = runs.iter().find(same)?.clone();
        let output = store.and_then(|store| store.output(&run.id));
        Some((run, output.map(SharedString::from)))
    });
    Ok(Shown { name, runs, opened })
}

/// How it went, in the words of Orca.
const fn status(run: &Run) -> &'static str {
    match (&run.outcome, run.ended) {
        (Outcome::Started(_), Some(Ended::Completed)) | (Outcome::Asked, _) => "Done",
        (Outcome::Started(_), Some(Ended::Closed)) => "Closed",
        (Outcome::Started(_), Some(Ended::Failed)) | (Outcome::Failed(_), _) => "Failed",
        (Outcome::Started(_), None) => "Launched",
        (Outcome::Skipped, _) => "Skipped",
        (Outcome::Missed, _) => "Missed",
    }
}

const fn cause(run: &Run) -> &'static str {
    match run.cause {
        Some(Cause::Scheduled) => "Scheduled",
        Some(Cause::Manual) => "Run now",
        Some(Cause::Event) => "Event",
        None => "",
    }
}

fn when(at: i64) -> String {
    Timestamp::from_second(at).map_or_default(|at| {
        let at = TimeZone::system().to_datetime(at);
        at.strftime("%F %R").to_string()
    })
}

impl Workbench {
    /// Show the runs of the automation `name`, or one of them.
    pub(in crate::workbench) fn show_runs(
        &mut self,
        name: String,
        opened: Option<&Run>,
        cx: &mut Context<Self>,
    ) {
        match read(self.bots.automations.as_ref(), name, opened) {
            Ok(shown) => self.automations.shown = Some(shown),
            Err(error) => self.automations.said = Some(error.into()),
        }
        cx.notify();
    }

    pub(super) fn runs_view(shown: &Shown, cx: &Context<Self>) -> Div {
        match &shown.opened {
            Some((run, output)) => Self::run_page(&shown.name, run, output.as_ref(), cx),
            None => Self::run_history(shown, cx),
        }
    }

    fn run_history(shown: &Shown, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let completed = shown
            .runs
            .iter()
            .filter(|run| run.ended == Some(Ended::Completed))
            .count();
        let summary = trf(
            "{} runs · {} completed",
            &[&shown.runs.len().to_string(), &completed.to_string()],
        );
        let back = button("runs-back", tr("Back"), false, cx)
            .debug_selector(|| "runs-back".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                this.automations.shown = None;
                cx.notify();
            }));
        let rows = shown.runs.iter().enumerate().map(|(index, run)| {
            let (name, wanted) = (shown.name.clone(), run.clone());
            div()
                .id(("automation-past-run", index))
                .debug_selector(move || format!("automation-past-run-{index}"))
                .flex()
                .flex_none()
                .gap_3()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(div().w_40().flex_none().child(when(run.at)))
                .child(div().w_32().flex_none().child(tr(status(run))))
                .child(div().text_color(muted).child(tr(cause(run))))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_runs(name.clone(), Some(&wanted), cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div().flex().items_center().gap_2().child(back).child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(shown.name.clone()),
                ),
            )
            .child(div().text_color(muted).child(summary))
            .children(
                shown
                    .runs
                    .is_empty()
                    .then(|| nothing(tr("No runs yet"), cx)),
            )
            .children(rows)
    }

    fn run_page(name: &str, run: &Run, output: Option<&SharedString>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let (back, again) = (name.to_owned(), (name.to_owned(), run.clone()));
        let back = button("run-back", tr("Back"), false, cx)
            .debug_selector(|| "run-back".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| this.show_runs(back.clone(), None, cx)));
        let reload = button("run-reload", tr("Reload"), false, cx).on_click(
            cx.listener(move |this, _, _, cx| this.show_runs(again.0.clone(), Some(&again.1), cx)),
        );
        let failure = match &run.outcome {
            Outcome::Failed(why) => Some(why.clone()),
            _ => None,
        };
        let mono = cx.theme().mono_font_family.clone();
        let said = output.filter(|output| !output.is_empty()).map_or_else(
            || div().text_color(muted).child(tr("No output.")),
            |output| {
                div()
                    .debug_selector(|| "run-output".to_owned())
                    .font_family(mono)
                    .child(output.clone())
            },
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(back)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{name} · {}", when(run.at))),
                    )
                    .child(div().child(tr(status(run))))
                    .child(div().text_color(muted).child(tr(cause(run))))
                    .child(div().flex_1())
                    .child(reload),
            )
            .children(failure.map(|why| {
                div()
                    .text_color(cx.theme().danger)
                    .child(trf("Run failed. {}", &[&why]))
            }))
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Output")))
            .child(
                div()
                    .p_2()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .child(said),
            )
    }
}
