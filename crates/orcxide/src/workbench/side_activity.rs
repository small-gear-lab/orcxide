// The "Activity" page of the right sidebar follows Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/bots/work/ChatWorkersActivity.tsx
//   src/renderer/src/components/bots/work/ActivitySection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the agent of the shown chat has set working: its workers, the open ones and then those that ended.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use crate::cli::{SessionWorker, WorkerState};
use crate::i18n::{tr, trf};

impl Workbench {
    pub(super) fn activity_panel(&self, cx: &Context<Self>) -> AnyElement {
        let workers = self.activity_workers();
        let chat = self.activity_chat_name();
        let (running, ended): (Vec<_>, Vec<_>) = workers
            .iter()
            .enumerate()
            .partition(|(_, worker)| worker.state == WorkerState::Running);
        // Those whose agent is at work are counted, not those that wait.
        let working = running
            .iter()
            .filter(|(_, worker)| self.is_working(&worker.dispatch))
            .count();
        let heading = if working == 0 {
            tr("Workers").to_owned()
        } else {
            let count = trf("{} running", &[&working.to_string()]);
            format!("{} · {count}", tr("Workers"))
        };
        let section = |title: String, rows: &[(usize, &SessionWorker)]| {
            let muted = cx.theme().muted_foreground;
            let rows = rows
                .iter()
                .map(|&(at, worker)| Self::worker_activity_row(at, worker, &chat, cx));
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .px_2()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .child(title),
                )
                .children(rows)
        };
        let mut sections = Vec::new();
        if running.is_empty() {
            sections.push(section(heading, &ended));
        } else {
            sections.push(section(heading, &running));
            if !ended.is_empty() {
                sections.push(section(tr("Completed").to_owned(), &ended));
            }
        }
        div()
            .id("side-activity-panel")
            .debug_selector(|| "side-activity-panel".to_owned())
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .px_2()
            .py_3()
            .children(sections)
            .into_any_element()
    }

    /// A worker: a press on it shows its terminal while there is one.
    fn worker_activity_row(
        at: usize,
        worker: &SessionWorker,
        chat: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let how = match worker.state {
            WorkerState::Running | WorkerState::Completed => None,
            WorkerState::Failed => Some(tr("Failed")),
            WorkerState::Stopped => Some(tr("Stopped")),
        };
        let started = trf("Started in {}", &[chat]);
        let under = how.map_or_else(|| started.clone(), |how| format!("{how} · {started}"));
        let stop = (worker.state == WorkerState::Running).then(|| {
            let (dispatch, name) = (worker.dispatch.clone(), worker.title.clone());
            button(("activity-stop", at), tr("Stop"), false, cx)
                .text_xs()
                .debug_selector(move || format!("activity-stop-{at}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_stop_worker(dispatch.clone(), &name, window, cx);
                }))
        });
        let terminal = worker.terminal;
        div()
            .id(("activity-worker", at))
            .debug_selector(move || format!("activity-worker-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(worker.title.clone()))
                    .child(div().truncate().text_xs().text_color(muted).child(under)),
            )
            .children(stop)
            .when_some(terminal, |row, session| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_worker(session, window, cx);
                    }))
            })
    }
}
