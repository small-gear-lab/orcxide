// The dock of the workers of a chat and the answering of their permission requests from it follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/tools/tasks/dock/WorkerDockRowLine.tsx
//   src/renderer/src/components/native-chat/worker-approvals/NativeChatWorkerApprovals.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The workers that the agent of a chat started: how far each is, and what it waits to be allowed.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use crate::cli::Started;
use crate::i18n::{tr, trf};
use crate::status::Status;
use crate::workbench::Workbench;
use crate::workbench::children::descendants;
use crate::workbench::dialog::button;

impl Workbench {
    /// The workers that the terminal of the chat started, those of their own workers among them.
    pub(super) fn chat_workers(&self, pane: crate::layout::Id) -> Vec<Started> {
        let Some(session) = self.panes.get(&pane).and_then(|pane| pane.session) else {
            return Vec::new();
        };
        let workers = self.workers();
        descendants(&[session], &workers)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Read the workers of the chat again.
    pub(in crate::workbench) fn read_chat_workers(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.chat.as_ref().map(|chat| chat.pane) else {
            return;
        };
        let workers = self.chat_workers(pane);
        if let Some(chat) = &mut self.chat
            && chat.workers != workers
        {
            chat.workers = workers;
            cx.notify();
        }
    }

    /// Answer what a worker asks for, as the person who reads the chat.
    fn answer_worker(&mut self, approval: &str, allow: bool, cx: &mut Context<Self>) {
        let Some(store) = &self.bots.automations else {
            return;
        };
        match crate::cli::answer_approval(store, approval, allow) {
            Ok(()) => {}
            Err(problem) => self.sidebar.report(problem),
        }
        self.read_chat_workers(cx);
        cx.notify();
    }

    /// A worker, a press on which shows its terminal, over what it asks to be allowed.
    fn worker_row(at: usize, worker: &Started, cx: &Context<Self>) -> Div {
        let state = match worker.status {
            Status::Working | Status::Running => tr("Running"),
            Status::Waiting => tr("Waiting on you"),
            Status::Failed => tr("Failed"),
            Status::Done => tr("Done"),
        };
        let terminal = worker.terminal;
        let row = div()
            .id(("docked-worker", at))
            .debug_selector(move || format!("docked-worker-{at}"))
            .flex()
            .gap_2()
            .pl_4()
            .when(terminal.is_some(), Styled::cursor_pointer)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{}: {}", worker.agent, worker.title)),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(state))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(session) = terminal {
                    this.show_worker(session, window, cx);
                }
            }));
        let asked = worker.asked.iter().enumerate().map(|(n, asked)| {
            let choose = |id: &'static str, label: &str, primary: bool, allow: bool| {
                let approval = asked.id.clone();
                button(id, label.to_owned(), primary, cx)
                    .debug_selector(move || format!("{id}-{at}-{n}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.answer_worker(&approval, allow, cx);
                    }))
            };
            div()
                .ml_4()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(trf("Allow {}?", &[&asked.title])),
                )
                .child(
                    div()
                        .id(("worker-asks", at * 100 + n))
                        .max_h(px(128.))
                        .overflow_y_scroll()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(asked.detail.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(choose("worker-allow", tr("Allow"), true, true))
                        .child(choose("worker-deny", tr("Deny"), false, false)),
                )
        });
        div().flex().flex_col().gap_1().child(row).children(asked)
    }

    pub(super) fn workers_dock(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        if chat.workers.is_empty() {
            return None;
        }
        let count = chat.workers.len();
        let title = if count == 1 {
            tr("1 worker").to_owned()
        } else {
            trf("{} workers", &[&count.to_string()])
        };
        let open = chat.opened.contains("docked-workers")
            || chat.workers.iter().any(|w| !w.asked.is_empty());
        let head = div()
            .id("docked-workers")
            .debug_selector(|| "docked-workers".to_owned())
            .flex()
            .gap_1()
            .cursor_pointer()
            .child(if open { "▾" } else { "▸" })
            .child(title)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_row("docked-workers", cx)));
        let rows = chat.workers.iter().enumerate();
        let rows = rows.map(|(at, worker)| Self::worker_row(at, worker, cx));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(head)
                .when(open, |dock| {
                    dock.child(
                        div()
                            .id("docked-worker-list")
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_h(px(240.))
                            .overflow_y_scroll()
                            .children(rows),
                    )
                }),
        )
    }

    /// Show a worker that waits for `apr_1`.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_has_worker(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.workers = vec![Started {
                asked: vec![crate::cli::Asked {
                    id: "apr_1".to_owned(),
                    title: "Bash".to_owned(),
                    detail: "make".to_owned(),
                }],
                creator: 0,
                terminal: None,
                title: "mend the roof".to_owned(),
                agent: "codex".to_owned(),
                directory: String::new(),
                status: Status::Waiting,
            }];
        }
        cx.notify();
    }
}
