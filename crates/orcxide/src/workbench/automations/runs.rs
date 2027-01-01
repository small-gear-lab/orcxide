// The run history of an automation, the page of one run, and what they say follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/automations/runs/AutomationRunHistory.tsx
//   src/renderer/src/components/automations/runs/AutomationRunDetailsPage.tsx
//   src/renderer/src/components/automations/automation-page-parts.tsx
// The list of all runs and the steps from one run to the next follow Orca, commit 544803b9c3fb:
//   src/renderer/src/components/automations/runs/AutomationRunsDashboard.tsx
//   src/renderer/src/components/automations/runs/automation-runs-dashboard-model.ts
//   src/renderer/src/components/automations/runs/AutomationRunsTable.tsx
//   src/renderer/src/components/automations/runs/AutomationRunTableCells.tsx
//   src/renderer/src/components/automations/runs/automation-run-workspace-display.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of one automation, the newest first, and what one of them printed.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::{Workbench, words};
use crate::automations::{Cause, Ended, Outcome, Run, Store, waiting};
use crate::cli::automation::rerun as again;
use crate::config::Surface;
use crate::i18n::{tr, trf};
use crate::workbench::dialog::button;
use crate::workbench::page::nothing;
use crate::workbench::{Backend, Id, Node, Tab};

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
            Self::Failed => said == "Failed",
            Self::Active => said == "Launched",
            Self::Skipped => said == "Skipped" || said == "Precheck skipped",
        }
    }
}

/// The runs that are shown in place of the list.
pub(super) struct Shown {
    /// Of whom; none for the runs of all automations.
    pub(super) of: Option<String>,
    /// The newest first, each with the name of its automation.
    runs: Vec<(String, Run)>,
    /// The runs of one automation are listed whole, rather than on its page.
    pub(super) listed: bool,
    /// The run that is opened, and what it printed.
    opened: Option<(String, Run, Option<SharedString>)>,
    /// What the agent of the opened run waits for, by what its terminal showed when the run was read.
    blocked: Option<SharedString>,
}

impl Shown {
    /// Whether one of the runs is open.
    pub(super) const fn is_opened(&self) -> bool {
        self.opened.is_some()
    }

    /// The run that is open, with the name of its automation.
    pub(super) fn opened_run(&self) -> Option<(String, Run)> {
        let opened = self.opened.as_ref();
        opened.map(|(name, run, _)| (name.clone(), run.clone()))
    }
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
    Ok(Shown {
        of,
        runs,
        listed: false,
        opened,
        blocked: None,
    })
}

impl Shown {
    /// The runs that are read, the newest first.
    pub(super) fn runs(&self) -> impl Iterator<Item = &Run> {
        self.runs.iter().map(|(_, run)| run)
    }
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

/// How many of the runs of one automation completed, over its history.
fn completed(shown: &Shown) -> String {
    let done = shown
        .runs
        .iter()
        .filter(|(_, run)| run.ended == Some(Ended::Completed))
        .count();
    let counts = [shown.runs.len().to_string(), done.to_string()];
    trf("{} runs · {} completed", &[&counts[0], &counts[1]])
}

/// The cards over the runs of all: how many succeeded and failed in the last day and week.
fn summary(shown: &Shown) -> [(&'static str, usize); 4] {
    let now = Timestamp::now().as_second();
    let (day, week) = (
        counted(&shown.runs, now - 24 * 3600, now),
        counted(&shown.runs, now - 7 * 24 * 3600, now),
    );
    [
        ("Successful · 24h", day.0),
        ("Failed · 24h", day.1),
        ("Successful · 7d", week.0),
        ("Failed · 7d", week.1),
    ]
}

/// How many succeeded and failed since `since`; one dated after `now` has not happened yet.
fn counted(runs: &[(String, Run)], since: i64, now: i64) -> (usize, usize) {
    let recent = runs
        .iter()
        .map(|(_, run)| run)
        .filter(|run| run.listed_at() >= since && run.listed_at() <= now);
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
        (Outcome::Skipped, _) => "Precheck skipped",
        // Orca's word for one that nothing could run in time.
        (Outcome::Missed, _) => "Skipped",
    }
}

/// How often a run that stands for several happened.
pub(super) fn times_said(run: &Run) -> Option<String> {
    (run.times > 1).then(|| {
        let at = words::date_time(run.listed_at());
        trf("{} times, most recently {}", &[&run.times.to_string(), &at])
    })
}

/// "Exit 1 · the last error line" of a check that skipped a run; none when it said nothing.
pub(super) fn skip_line(run: &Run) -> Option<String> {
    let (code, line) = run.checked.as_ref()?.detail()?;
    Some(code.map_or_else(
        || line.to_owned(),
        |code| trf("Exit {} · {}", &[&code.to_string(), line]),
    ))
}

/// What a run that was skipped by its check printed: the errors, then the rest.
fn check_output(run: &Run) -> Option<String> {
    let checked = run.checked.as_ref()?;
    let parts = [checked.stderr.trim(), checked.stdout.trim()];
    let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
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
        crate::dates::day_year_time(at)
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
        // What was listed stays so on the way to a run and back.
        let listed = (self.automations.shown.as_ref()).is_some_and(|s| s.listed && s.of == of);
        if (self.automations.shown.as_ref()).is_none_or(|s| s.of != of) {
            self.automations.prompt_open = false;
        }
        match read(self.bots.automations.as_ref(), of, opened) {
            Ok(mut shown) => {
                shown.listed = listed;
                shown.blocked = self.blocked_run(&shown);
                self.automations.shown = Some(shown);
            }
            Err(error) => self.automations.said = Some(error.into()),
        }
        cx.notify();
    }

    /// What the agent of the opened run is waiting for a person to answer.
    fn blocked_run(&self, shown: &Shown) -> Option<SharedString> {
        let (name, run, _) = shown.opened.as_ref()?;
        let client = match &self.backend {
            Backend::Daemon(client) => Some(&**client),
            Backend::Local(_) => None,
        };
        let blocked = waiting::dialog(run, || waiting::shown(client, run))?;
        let of = self.automations.list.iter().find(|(a, _)| a.name == *name);
        let agent = of.map(|(a, _)| {
            let known = orcxide_core::AGENTS.iter().find(|k| k.id == a.agent);
            known.map_or(a.agent.as_str(), |known| known.name)
        });
        Some(blocked.said(agent).into())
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

    /// Show the workspace of a run, with the terminals that were opened for it in tabs: that of its agent, of the
    /// setup, and of the default tabs.
    fn open_run_workspace(
        &mut self,
        name: &str,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = run.workspace.clone() else {
            return;
        };
        if !path.is_dir() {
            self.automations.said = Some(tr("Workspace is no longer available.").into());
            cx.notify();
            return;
        }
        let ours = match &self.backend {
            Backend::Daemon(client) => run.daemon.as_ref() == Some(&client.since),
            Backend::Local(_) => false,
        };
        let of = self.automations.list.iter().find(|(a, _)| a.name == name);
        let agent = of.map(|(automation, _)| automation.agent.clone());
        let chat = of.is_some_and(|(a, _)| a.options.surface == Some(Surface::Chat));
        let agent_terminal = match run.outcome {
            Outcome::Started(id) => Some((None, id, agent)),
            _ => None,
        };
        let others = run.tabs.iter();
        let others = others.map(|(title, id)| (Some(title.clone()), *id, None));
        let held: HashSet<u64> = self.panes.values().filter_map(|p| p.session).collect();
        let wanted: Vec<_> = agent_terminal
            .into_iter()
            .chain(others)
            .filter(|(_, id, _)| ours && !held.contains(id))
            .collect();
        if self.show_elsewhere(path.clone(), cx) {
            return;
        }
        self.enter_workspace(Some(path.clone()));
        let mut first = None;
        let mut as_chat = None;
        for (title, session, agent) in wanted {
            // One that was closed is not brought back.
            let Ok(opened) = self.backend.attach(session) else {
                continue;
            };
            let pane = self.add_pane(Ok(opened), Some(session), window, cx);
            let id = self.next_id();
            let status_file = agent.as_ref().and_then(|_| run.status_file.clone());
            if chat && status_file.is_some() {
                as_chat = Some(pane);
            }
            let tabs = &mut self.workspace_mut().tabs;
            first.get_or_insert(tabs.len());
            tabs.push(run_tab(id, pane, status_file, agent, title));
        }
        if let Some(index) = first {
            self.show_tab(index, window, cx);
            // What `show_workspace` brings to the workspace that it shows.
            self.follow_active_lines(cx);
            self.refresh_side(window, cx);
            self.ready_views(window, cx);
        } else {
            self.show_workspace(Some(path), window, cx);
        }
        if let Some(pane) = as_chat {
            self.show_chat_of(pane, window, cx);
        }
        cx.notify();
    }

    pub(super) fn runs_view(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        if let Some((name, run, output)) = &shown.opened {
            return Self::run_page(shown, name, run, output.as_ref(), cx);
        }
        let one = shown.of.as_ref().filter(|_| !shown.listed);
        let one = one.and_then(|name| {
            let list = &self.automations.list;
            list.iter().find(|(automation, _)| automation.name == *name)
        });
        match one {
            Some((automation, _)) => self.detail_page(automation, shown, cx),
            None => self.run_history(shown, cx),
        }
    }

    /// The runs that the history of `shown` lists, newest first; the page of one automation shows the newest of them.
    pub(super) fn visible_runs<'a>(&self, shown: &'a Shown, cx: &App) -> Vec<&'a (String, Run)> {
        let (query, which) = match &self.automations.run_search {
            Some((input, _)) if shown.of.is_none() => (
                input.read(cx).value().trim().to_lowercase(),
                self.automations.run_status,
            ),
            _ => (String::new(), Which::All),
        };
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
        let runs = shown.runs.iter().filter(found);
        let on_page = shown.of.is_some() && !shown.listed;
        runs.take(if on_page {
            super::detail::RECENT
        } else {
            usize::MAX
        })
        .collect()
    }

    fn run_history(&self, shown: &Shown, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let all = shown.of.is_none();
        let back = (!all).then(|| {
            button("runs-back", tr("Back"), false, cx)
                .debug_selector(|| "runs-back".to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    // Back to the page of the automation whose runs these are.
                    if let Some(shown) = &mut this.automations.shown {
                        shown.listed = false;
                    }
                    cx.notify();
                }))
        });
        let rows: Vec<_> = self
            .visible_runs(shown, cx)
            .into_iter()
            .enumerate()
            .map(|(index, (name, run))| self.past_run_row(index, shown, name, run, cx))
            .collect();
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
        let filters = all.then(|| self.run_filters(cx));
        let cards = all.then(|| Self::summary_cards(shown, cx));
        let counts = (!all).then(|| div().text_color(muted).child(completed(shown)));
        let header = (!rows.is_empty()).then(|| Self::runs_header(all, cx));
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
                    .children(filters)
                    .children(search),
            )
            .children(counts)
            .children(cards)
            .children(header)
            .children(none.into_iter().map(|line| nothing(tr(line), cx)))
            .children(rows)
    }

    fn summary_cards(shown: &Shown, cx: &Context<Self>) -> Div {
        let cards = summary(shown).into_iter().map(|(label, count)| {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr(label)),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::MEDIUM)
                        .child(count.to_string()),
                )
        });
        div()
            .debug_selector(|| "run-summary".to_owned())
            .flex()
            .gap_2()
            .children(cards)
    }

    /// "Filters" over the runs of all, by how they went.
    fn run_filters(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let chosen = self.automations.run_status;
        let said = if chosen == Which::All {
            tr("Filters").to_owned()
        } else {
            format!("{} 1", tr("Filters"))
        };
        let trigger = Button::new("run-filters")
            .debug_selector(|| "run-filters".to_owned())
            .icon(IconName::ListFilter)
            .label(said)
            .outline()
            .small();
        let workbench = cx.weak_entity();
        Popover::new("run-filter-menu")
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let hover = cx.theme().accent;
                let rows = Which::ALL.map(|(value, id, label)| {
                    let (workbench, popover) = (workbench.clone(), popover.clone());
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .flex()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |row| row.bg(hover))
                        .child(div().w_3().flex_none().child(if chosen == value {
                            "\u{2713}"
                        } else {
                            ""
                        }))
                        .child(tr(label))
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            let _ = workbench.update(cx, |this, cx| {
                                this.automations.run_status = value;
                                cx.notify();
                            });
                        })
                });
                div().flex().flex_col().w(px(192.)).text_sm().children(rows)
            })
    }

    /// The headings over the runs; those of all say whose each is.
    fn runs_header(all: bool, cx: &Context<Self>) -> Div {
        div()
            .debug_selector(|| "run-headings".to_owned())
            .flex()
            .flex_none()
            .gap_3()
            .px_2()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().w_40().flex_none().child(tr("Run")))
            .children(all.then(|| div().w_48().flex_none().child(tr("Automation"))))
            .child(div().w_40().flex_none().child(tr("Result")))
            .child(div().flex_1().min_w_0().child(tr("Workspace")))
            .child(div().w_20().flex_none().text_right().child(tr("Spend")))
    }

    /// Which workspace a run was in, as its column says it.
    fn run_workspace(&self, run: &Run) -> (String, bool) {
        let Some(path) = &run.workspace else {
            return (tr("Not launched").to_owned(), true);
        };
        if !path.exists() {
            return (tr("Removed").to_owned(), true);
        }
        (self.labels_of(path).1, false)
    }

    fn past_run_row(
        &self,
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
        let said = status(run);
        let dot = match said {
            "Failed" => cx.theme().danger,
            "Done" => cx.theme().success,
            _ => muted,
        };
        let (workspace, faded) = self.run_workspace(run);
        let cursor = self.automations.run_cursor.as_ref();
        let current = cursor.is_some_and(|(n, id)| n == name && *id == run.id);
        div()
            .id(("automation-past-run", index))
            .relative()
            .when(current, |row| row.bg(cx.theme().sidebar_accent))
            .children(current.then(|| self.follow_cursor()))
            .debug_selector(move || format!("automation-past-run-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .w_40()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(words::date_time(run.listed_at()))
                    .children(times_said(run).map(|said| {
                        div()
                            .debug_selector(move || format!("automation-past-run-{index}-times"))
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(said)
                    })),
            )
            .children(named)
            .child(
                div()
                    .w_40()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(6.)).flex_none().rounded_full().bg(dot))
                            .child(div().truncate().child(tr(said))),
                    )
                    .children(skip_line(run).map(|line| {
                        div()
                            .debug_selector(move || format!("automation-past-run-{index}-detail"))
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(line)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(faded, |cell| cell.text_color(muted))
                    .child(workspace),
            )
            .child(div().w_20().flex_none().text_right().child(spend(run)))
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
        let skipped = run.why.clone().map(|why| {
            div()
                .debug_selector(|| "run-why".to_owned())
                .text_color(muted)
                .child(why)
        });
        let said = said_by(run, output, cx);
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let boxed = |content: Div| {
            content
                .p_2()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
        };
        let opened = (name.to_owned(), run.clone());
        let workspace = run.workspace.as_ref().map(|workspace| {
            let open = button("run-open-workspace", tr("Open workspace"), false, cx)
                .debug_selector(|| "run-open-workspace".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_run_workspace(&opened.0, &opened.1, window, cx);
                }));
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(heading("Workspace"))
                .child(workspace.display().to_string())
                .child(div().flex_1())
                .child(open)
        });
        let blocked = shown.blocked.clone().map(|said| {
            div()
                .debug_selector(|| "run-blocked".to_owned())
                .text_color(cx.theme().warning)
                .child(said)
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
            .children(skipped)
            .children(blocked)
            .child(div().text_color(muted).child(usage(run)))
            .children(workspace)
            .child(heading("Output"))
            .child(boxed(div()).child(said))
    }
}

/// What a run gave: what its agent answered, else what its check or its terminal printed.
fn said_by(run: &Run, output: Option<&SharedString>, cx: &App) -> Div {
    if let Some(answer) = &run.answer {
        return div()
            .debug_selector(|| "run-answer".to_owned())
            .child(answer.clone());
    }
    let printed = check_output(run).map(SharedString::from);
    let printed = printed.or_else(|| output.filter(|output| !output.is_empty()).cloned());
    printed.map_or_else(
        || {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr("No output."))
        },
        |printed| {
            div()
                .debug_selector(|| "run-output".to_owned())
                .font_family(cx.theme().mono_font_family.clone())
                .child(printed)
        },
    )
}

/// The tab of a terminal that a run left.
fn run_tab(
    id: Id,
    pane: Id,
    status_file: Option<PathBuf>,
    agent: Option<String>,
    title: Option<String>,
) -> Tab {
    Tab {
        id,
        status_file,
        status: None,
        unread: false,
        agent,
        idle_since: None,
        resting: None,
        to_resume: false,
        name: title.filter(|title| !title.is_empty()),
        custom_title: None,
        chat_name: None,
        host: None,
        layout: Node::Pane(pane),
        active: pane,
        zoomed: false,
        pinned: false,
        color: None,
        cleared: None,
    }
}
