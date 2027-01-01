// The tree of a Workflow run follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/native-chat/tools/tasks/dock/WorkerDockWorkflowTree.tsx
//   src/renderer/src/components/native-chat/tools/tasks/dock/worker-dock-workflow-words.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of the Workflow tool of Claude Code over the message box, with their phases and agents.

use std::collections::HashMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use crate::i18n::{tr, trf};
use crate::structured::workflow::{Agent, State, Workflow};
use crate::workbench::Workbench;

#[derive(Default)]
pub(in crate::workbench) struct Runs {
    runs: Vec<Workflow>,
    /// The phases that the user opened or closed, by task and number; another is open while it runs or failed.
    open: HashMap<(String, Option<u64>), bool>,
}

impl Runs {
    pub(in crate::workbench) fn told(&mut self, runs: Vec<Workflow>) {
        self.open
            .retain(|(task, _), _| runs.iter().any(|run| run.task == *task));
        self.runs = runs;
    }
}

const fn word(state: State) -> &'static str {
    match state {
        State::Queued => "Queued",
        State::Running => "Running",
        State::Done => "Done",
        State::Failed => "Failed",
        State::Stopped => "Stopped",
    }
}

/// How a phase stands, by its agents.
fn phase_state(agents: &[&Agent]) -> State {
    let any = |state| agents.iter().any(|agent| agent.state == state);
    [State::Running, State::Failed, State::Stopped]
        .into_iter()
        .find(|state| any(*state))
        .unwrap_or_else(|| {
            if !agents.is_empty() && agents.iter().all(|a| a.state == State::Done) {
                State::Done
            } else {
                State::Queued
            }
        })
}

fn agent_row(agent: &Agent, muted: Hsla, danger: Hsla) -> Div {
    let said = agent.tool.clone().or_else(|| agent.error.clone());
    div()
        .flex()
        .gap_2()
        .pl_6()
        .text_xs()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(agent.label.clone()),
        )
        .children(said.map(|said| div().min_w_0().truncate().text_color(muted).child(said)))
        .child(
            div()
                .flex_none()
                .text_color(if agent.state == State::Failed {
                    danger
                } else {
                    muted
                })
                .child(tr(word(agent.state))),
        )
}

impl Workbench {
    fn workflow_phase(chat: &Chat, run: &Workflow, phase: Option<u64>, cx: &Context<Self>) -> Div {
        let agents: Vec<_> = run.agents_of(phase).collect();
        let state = phase_state(&agents);
        let key = (run.task.clone(), phase);
        let open = chat
            .workflows
            .open
            .get(&key)
            .copied()
            .unwrap_or(matches!(state, State::Running | State::Failed))
            && !agents.is_empty();
        let title = phase.map_or_else(
            || tr("Agents").to_owned(),
            |number| {
                run.phases
                    .iter()
                    .find(|(index, title)| *index == number && !title.is_empty())
                    .map_or_else(
                        || trf("Phase {}", &[&number.to_string()]),
                        |(_, title)| title.clone(),
                    )
            },
        );
        let done = agents.iter().filter(|a| a.state == State::Done).count();
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let id = format!("workflow-{}-{}", run.task, phase.unwrap_or(u64::MAX));
        let row = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .flex()
            .gap_2()
            .items_center()
            .text_xs()
            .cursor_pointer()
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall(),
            )
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(state != State::Running && state != State::Done, |row| {
                row.child(div().text_color(muted).child(tr(word(state))))
            })
            .when(!agents.is_empty(), |row| {
                row.child(format!("{done}/{}", agents.len()))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(chat) = &mut this.chat {
                    chat.workflows.open.insert(key.clone(), !open);
                    cx.notify();
                }
            }));
        div().child(row).when(open, |phase| {
            phase.children(agents.iter().map(|a| agent_row(a, muted, danger)))
        })
    }

    pub(super) fn workflow_trees(chat: &Chat, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if chat.workflows.runs.is_empty() {
            return None;
        }
        let runs = chat.workflows.runs.iter().map(|run| {
            let unphased = run.agents_of(None).next().is_some().then_some(None);
            let phases = run.phases.iter().map(|(number, _)| Some(*number));
            let done = run.agents.iter().filter(|a| a.state == State::Done).count();
            let mut progress = trf(
                "{} of {} dispatched agents done",
                &[&done.to_string(), &run.agents.len().to_string()],
            );
            if run.failed == Some(true) {
                progress = format!("{} · {progress}", tr("Run failed"));
            }
            div()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .text_sm()
                        .child(div().flex_1().min_w_0().truncate().child(run.name.clone()))
                        .child(div().flex_none().text_xs().child(progress)),
                )
                .children(
                    phases
                        .chain(unphased)
                        .map(|phase| Self::workflow_phase(chat, run, phase, cx)),
                )
        });
        Some(
            div()
                .id("workflow-runs")
                .debug_selector(|| "workflow-runs".to_owned())
                .w_full()
                .flex_none()
                .max_h_48()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .children(runs),
        )
    }
}
