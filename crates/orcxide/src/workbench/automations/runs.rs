// The run history of an automation, the page of one run, and what they say follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/automations/runs/AutomationRunHistory.tsx
//   src/renderer/src/components/automations/runs/AutomationRunDetailsPage.tsx
//   src/renderer/src/components/automations/automation-page-parts.tsx
// The list of all runs and the steps from one run to the next follow Orca, commit 544803b9c3fb:
//   src/renderer/src/components/automations/runs/AutomationRunsDashboard.tsx
//   src/renderer/src/components/automations/runs/automation-runs-dashboard-model.ts
//   src/renderer/src/components/automations/runs/AutomationRunsTable.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of one automation, the newest first, and what one of them printed.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::Workbench;
use crate::automations::{Cause, Ended, Outcome, Run, Store};
use crate::cli::automation::rerun as again;
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::page::nothing;

/// Which of all runs are listed, by how they went.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    #[default]
    All,
    Successful,
    Failed,
    Active,
    Skipped,
}

impl Which {
    const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::All, "runs-all", "All statuses"),
        (Self::Successful, "runs-successful", "Successful"),
        (Self::Failed, "runs-failed", "Failed"),
        (Self::Active, "runs-active", "In progress"),
        (Self::Skipped, "runs-skipped", "Skipped"),
    ];

    fn takes(self, run: &Run) -> bool {
        let said = status(run);
        match self {
            Self::All => true,
            Self::Successful => said == "Done",
            Self::Failed => said == "Failed" || said == "Missed",
            Self::Active => said == "Launched",
            Self::Skipped => said == "Skipped",
        }
    }
}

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

/// The estimated cost of a run; a dash when it is not known.
fn spend(run: &Run) -> String {
    let cost = run.usage.as_ref().and_then(|usage| usage.cost.clone());
    cost.unwrap_or_else(|| "\u{2014}".to_owned())
}

/// What a run used, as the page of one says it, in the words of Orca.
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
pub(super) const fn status(run: &Run) -> &'static str {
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
            Some((name, run, output)) => Self::run_page(shown, name, run, output.as_ref(), cx),
            None => self.run_history(shown, cx),
        }
    }

    fn run_history(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let all = shown.of.is_none();
        let (query, which) = match &self.automations.run_search {
            Some((input, _)) if all => (
                input.read(cx).value().trim().to_lowercase(),
                self.automations.run_status,
            ),
            _ => (String::new(), Which::All),
        };
        let back = (!all).then(|| {
            button("runs-back", tr("Back"), false, cx)
                .debug_selector(|| "runs-back".to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.automations.shown = None;
                    cx.notify();
                }))
        });
        let found = |(name, run): &&(String, Run)| {
            which.takes(run)
                && (query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || tr(status(run)).to_lowercase().contains(&query)
                    || run
                        .answer
                        .as_ref()
                        .is_some_and(|said| said.to_lowercase().contains(&query)))
        };
        let rows: Vec<_> = shown
            .runs
            .iter()
            .filter(found)
            .enumerate()
            .map(|(index, (name, run))| Self::past_run_row(index, shown, name, run, cx))
            .collect();
        let statuses = all.then(|| {
            let chips = Which::ALL.map(|(value, id, label)| {
                button(id, tr(label), which == value, cx)
                    .debug_selector(move || id.to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.automations.run_status = value;
                        cx.notify();
                    }))
            });
            div().flex().flex_wrap().gap_1().children(chips)
        });
        let none = if shown.runs.is_empty() && all {
            vec![
                "No runs yet",
                "Runs appear here after an automation is triggered.",
            ]
        } else if shown.runs.is_empty() {
            vec!["No runs yet."]
        } else if rows.is_empty() {
            vec!["No matches in loaded runs"]
        } else {
            Vec::new()
        };
        let title = shown.of.clone();
        let search = self.automations.run_search.as_ref().filter(|_| all);
        let search = search.map(|(input, _)| {
            div()
                .w_64()
                .child(Input::new(input).small().cleanable(true))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(back)
                    .children(
                        title.map(|title| div().font_weight(FontWeight::SEMIBOLD).child(title)),
                    )
                    .children(search),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .text_color(muted)
                    .children(summary(shown).into_iter().map(|line| div().child(line))),
            )
            .children(statuses)
            .children(none.into_iter().map(|line| nothing(tr(line), cx)))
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
            .child(div().text_color(muted).child(spend(run)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_runs(of.clone(), Some((&wanted.0, &wanted.1)), cx);
            }))
    }

    /// The button that goes to the run before or after the one that is open, in the order of the history.
    fn step(
        shown: &Shown,
        to: Option<usize>,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let target = to.and_then(|to| shown.runs.get(to)).cloned();
        let of = shown.of.clone();
        button(id, tr(label), false, cx)
            .debug_selector(move || id.to_owned())
            .when(target.is_none(), |button| button.opacity(0.4))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some((name, run)) = &target {
                    this.show_runs(of.clone(), Some((name, run)), cx);
                }
            }))
    }

    /// The buttons to the runs before and after `run`.
    fn steps(
        shown: &Shown,
        name: &str,
        run: &Run,
        cx: &Context<Self>,
    ) -> (Stateful<Div>, Stateful<Div>) {
        let at = shown
            .runs
            .iter()
            .position(|(one, past)| one == name && past.id == run.id && past.at == run.at);
        let older = at.map(|at| at + 1);
        let newer = at.and_then(|at| at.checked_sub(1));
        (
            Self::step(shown, older, "older-run", "Older run", cx),
            Self::step(shown, newer, "newer-run", "Newer run", cx),
        )
    }

    fn run_page(
        shown: &Shown,
        name: &str,
        run: &Run,
        output: Option<&SharedString>,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let of = shown.of.clone();
        let (older, newer) = Self::steps(shown, name, run, cx);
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
        // What the agent answered is what the run gave; what its terminal printed, where it answered nothing.
        let said = run.answer.clone().map_or_else(
            || {
                output.filter(|output| !output.is_empty()).map_or_else(
                    || div().text_color(muted).child(tr("No output.")),
                    |output| {
                        div()
                            .debug_selector(|| "run-output".to_owned())
                            .font_family(mono)
                            .child(output.clone())
                    },
                )
            },
            |answer| {
                div()
                    .debug_selector(|| "run-answer".to_owned())
                    .child(answer)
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
                    .child(older)
                    .child(newer)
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
            .child(heading("Output"))
            .child(boxed(div()).child(said))
    }
}
