// The run history of an automation, the page of one run, and what they say follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/automations/runs/AutomationRunHistory.tsx
//   src/renderer/src/components/automations/runs/AutomationRunDetailsPage.tsx
//   src/renderer/src/components/automations/automation-page-parts.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of one automation, the newest first, and what one of them printed.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::Workbench;
use crate::automations::{Cause, Ended, Outcome, Run, Store};
use crate::cli::automation::rerun as again;
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::page::nothing;

/// The runs that are shown in place of the list.
pub(super) struct Shown {
    /// Of whom; none for the runs of all automations.
    pub(super) of: Option<String>,
    /// The newest first, each with the name of its automation.
    runs: Vec<(String, Run)>,
    /// The run that is opened, and what it printed.
    opened: Option<(String, Run, Option<SharedString>)>,
}

/// The runs of `of`, or of all, with the one of `opened` opened when it is still there.
pub(super) fn read(
    store: Option<&Store>,
    of: Option<String>,
    opened: Option<(&str, &Run)>,
) -> Result<Shown, String> {
    let history = match store {
        Some(store) => store.history()?.runs,
        None => BTreeMap::new(),
    };
    let mut runs: Vec<(String, Run)> = history
        .into_iter()
        .filter(|(name, _)| of.as_ref().is_none_or(|of| of == name))
        .flat_map(|(name, runs)| runs.into_iter().map(move |run| (name.clone(), run)))
        .collect();
    runs.reverse();
    runs.sort_by_key(|(_, run)| Reverse(run.at));
    // A run of before has no name of its own, and is told by its time.
    let opened = opened.and_then(|(name, wanted)| {
        let same =
            |(of, run): &&(String, Run)| of == name && run.id == wanted.id && run.at == wanted.at;
        let (name, run) = runs.iter().find(same)?.clone();
        let output = store.and_then(|store| store.output(&run.id));
        Some((name, run, output.map(SharedString::from)))
    });
    Ok(Shown { of, runs, opened })
}

/// The tokens and the estimated cost, in the words of Orca.
fn usage(run: &Run) -> String {
    let Some(usage) = &run.usage else {
        return tr("Usage unavailable").to_owned();
    };
    let cost = usage.cost.as_deref().unwrap_or("\u{2014}");
    trf("{} tokens · {}", &[&usage.tokens.to_string(), cost])
}

/// What heads a history: of one automation how many runs and how many of them completed, of all how many succeeded and
/// failed lately.
fn summary(shown: &Shown) -> Vec<String> {
    if shown.of.is_some() {
        let completed = shown
            .runs
            .iter()
            .filter(|(_, run)| run.ended == Some(Ended::Completed))
            .count();
        let counts = [shown.runs.len().to_string(), completed.to_string()];
        return vec![trf("{} runs · {} completed", &[&counts[0], &counts[1]])];
    }
    let now = Timestamp::now().as_second();
    let (day, week) = (
        counted(&shown.runs, now - 24 * 3600),
        counted(&shown.runs, now - 7 * 24 * 3600),
    );
    [
        ("Successful · 24h: {}", day.0),
        ("Failed · 24h: {}", day.1),
        ("Successful · 7d: {}", week.0),
        ("Failed · 7d: {}", week.1),
    ]
    .map(|(words, count)| trf(words, &[&count.to_string()]))
    .to_vec()
}

/// How many succeeded and failed since `since`.
fn counted(runs: &[(String, Run)], since: i64) -> (usize, usize) {
    let recent = runs
        .iter()
        .map(|(_, run)| run)
        .filter(|run| run.at >= since);
    recent.fold((0, 0), |(done, failed), run| match status(run) {
        "Done" => (done + 1, failed),
        "Failed" => (done, failed + 1),
        _ => (done, failed),
    })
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
    /// Show the runs of the automation `of`, or of all, or one of them.
    pub(in crate::workbench) fn show_runs(
        &mut self,
        of: Option<String>,
        opened: Option<(&str, &Run)>,
        cx: &mut Context<Self>,
    ) {
        match read(self.bots.automations.as_ref(), of, opened) {
            Ok(shown) => self.automations.shown = Some(shown),
            Err(error) => self.automations.said = Some(error.into()),
        }
        cx.notify();
    }

    /// Run a past run again, and show the history that it goes into.
    fn rerun(&self, name: String, id: String, window: &Window, cx: &Context<Self>) {
        let Some(store) = self.bots.automations.as_ref().map(Store::directory) else {
            return;
        };
        let of = self.automations.shown.as_ref().and_then(|s| s.of.clone());
        let doing = cx.background_spawn(async move { again(&Store::new(store), &name, &id) });
        cx.spawn_in(window, async move |this, cx| {
            let done = doing.await;
            let _ = this.update(cx, |this, cx| {
                this.show_runs(of, None, cx);
                this.read_bot_page(cx);
                if let Err(error) = done {
                    this.automations.said = Some(error.into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn runs_view(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        match &shown.opened {
            Some((name, run, output)) => {
                Self::run_page(shown.of.clone(), name, run, output.as_ref(), cx)
            }
            None => self.run_history(shown, cx),
        }
    }

    fn run_history(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let query = if shown.of.is_none() {
            self.automation_query(cx).to_lowercase()
        } else {
            String::new()
        };
        let back = button("runs-back", tr("Back"), false, cx)
            .debug_selector(|| "runs-back".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                this.automations.shown = None;
                cx.notify();
            }));
        let found = |(name, run): &&(String, Run)| {
            query.is_empty()
                || name.to_lowercase().contains(&query)
                || tr(status(run)).to_lowercase().contains(&query)
                || run
                    .answer
                    .as_ref()
                    .is_some_and(|said| said.to_lowercase().contains(&query))
        };
        let rows = shown.runs.iter().filter(found).enumerate();
        let rows = rows.map(|(index, (name, run))| Self::past_run_row(index, shown, name, run, cx));
        let title = shown
            .of
            .clone()
            .unwrap_or_else(|| tr("All runs").to_owned());
        let search = shown.of.is_none().then(|| self.automation_search());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(back)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .children(search.flatten()),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .text_color(muted)
                    .children(summary(shown).into_iter().map(|line| div().child(line))),
            )
            .children(
                shown
                    .runs
                    .is_empty()
                    .then(|| nothing(tr("No runs yet"), cx)),
            )
            .children(rows)
    }

    fn past_run_row(
        index: usize,
        shown: &Shown,
        name: &str,
        run: &Run,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let (of, wanted) = (shown.of.clone(), (name.to_owned(), run.clone()));
        let named = shown
            .of
            .is_none()
            .then(|| div().w_48().flex_none().truncate().child(name.to_owned()));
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
            .children(named)
            .child(div().w_32().flex_none().child(tr(status(run))))
            .child(
                div()
                    .w_32()
                    .flex_none()
                    .text_color(muted)
                    .child(tr(cause(run))),
            )
            .child(div().text_color(muted).child(usage(run)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_runs(of.clone(), Some((&wanted.0, &wanted.1)), cx);
            }))
    }

    fn run_page(
        of: Option<String>,
        name: &str,
        run: &Run,
        output: Option<&SharedString>,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let (back, again) = (of.clone(), (of, name.to_owned(), run.clone()));
        let back = button("run-back", tr("Back"), false, cx)
            .debug_selector(|| "run-back".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| this.show_runs(back.clone(), None, cx)));
        let reload = button("run-reload", tr("Reload"), false, cx).on_click(cx.listener(
            move |this, _, _, cx| {
                this.show_runs(again.0.clone(), Some((&again.1, &again.2)), cx);
            },
        ));
        // A run that goes on has nothing to be run again yet, and one of before has no name to be found by.
        let over = !(matches!(run.outcome, Outcome::Started(_)) && run.ended.is_none());
        let rerun = (over && !run.id.is_empty()).then(|| {
            let (name, id) = (name.to_owned(), run.id.clone());
            button("run-again", tr("Rerun"), false, cx)
                .debug_selector(|| "run-again".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.rerun(name.clone(), id.clone(), window, cx);
                }))
        });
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
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let boxed = |content: Div| {
            content
                .p_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
        };
        let answer = run.answer.clone().map(|answer| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .debug_selector(|| "run-answer".to_owned())
                .child(heading("Last reply"))
                .child(boxed(div().child(answer)))
        });
        let workspace = run.workspace.as_ref().map(|workspace| {
            div()
                .flex()
                .gap_2()
                .child(heading("Workspace"))
                .child(workspace.display().to_string())
        });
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
                    .children(rerun)
                    .child(reload),
            )
            .children(failure.map(|why| {
                div()
                    .text_color(cx.theme().danger)
                    .child(trf("Run failed. {}", &[&why]))
            }))
            .child(div().text_color(muted).child(usage(run)))
            .children(workspace)
            .children(answer)
            .child(heading("Output"))
            .child(boxed(div()).child(said))
    }
}
