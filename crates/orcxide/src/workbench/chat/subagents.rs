// The sub-agents of a chat and their words follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/subagents/NativeChatSubagentRun.tsx
//   src/renderer/src/components/native-chat/subagents/NativeChatSubagentHead.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A sub-agent in the chat: one line for what it was asked, which opens to what it does.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{Message, Subagent, SubagentState};

use super::{Chat, rows, tools};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

fn state(agent: &Subagent) -> &'static str {
    tr(match agent.state {
        SubagentState::Working => "working",
        SubagentState::Completed => "completed",
        SubagentState::Failed => "failed",
    })
}

impl Workbench {
    pub(super) fn subagent_row(
        chat: &Chat,
        index: usize,
        id: &str,
        agent: &Subagent,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = format!("agent-{id}");
        let open = chat.opened.contains(&key);
        let calls = agent.calls();
        let count = if calls == 1 {
            tr("1 tool call").to_owned()
        } else {
            trf("{} tool calls", &[&calls.to_string()])
        };
        let title = if agent.description.is_empty() {
            agent.kind.clone()
        } else {
            agent.description.clone()
        };
        let head = div()
            .id(("subagent", index))
            .debug_selector(move || format!("subagent-{index}"))
            .flex()
            .gap_2()
            .cursor_pointer()
            .child(if open { "▾" } else { "▸" })
            .child(div().min_w_0().truncate().child(title))
            .child(div().opacity(0.6).child(agent.kind.clone()))
            .child(
                div()
                    .opacity(0.6)
                    .child(format!("{} · {count}", state(agent))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
        let steps = open.then(|| {
            let steps =
                agent.steps.iter().enumerate().map(|(at, step)| {
                    Self::subagent_step(chat, &format!("step-{id}-{at}"), step, cx)
                });
            div()
                .id(("subagent-steps", index))
                .debug_selector(|| "subagent-steps".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .max_h(px(320.))
                .overflow_y_scroll()
                .pl_4()
                .border_l_1()
                .border_color(cx.theme().border)
                .children(steps)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .children(steps)
            .into_any_element()
    }

    /// A step of a sub-agent: what was said to or by it, or a call, which opens as those of the chat do.
    fn subagent_step(chat: &Chat, key: &str, step: &Message, cx: &Context<Self>) -> AnyElement {
        if !step.tool {
            let color = if step.from_user || step.aside.is_some() {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            };
            let number = key.bytes().fold(0_usize, |sum, byte| {
                sum.wrapping_mul(31).wrapping_add(usize::from(byte))
            });
            return div()
                .text_color(color)
                .child(rows::words(number, &step.text, Self::noting(chat.pane, cx)))
                .into_any_element();
        }
        let call = step.call.as_deref();
        let open = chat.opened.contains(key);
        let key = key.to_owned();
        let toggled = key.clone();
        let full = chat.opened.contains(&tools::full_key(&key));
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(ElementId::Name(key.clone().into()))
                    .opacity(0.6)
                    .truncate()
                    .cursor_pointer()
                    .child(tools::title(step))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&toggled, cx))),
            )
            .children(
                call.filter(|_| open)
                    .map(|call| tools::detail(&key, call, full, cx)),
            )
            .into_any_element()
    }

    /// The line above the field that counts the sub-agents at work.
    pub(super) fn agents_at_work(chat: &Chat) -> Option<Div> {
        let working = chat
            .messages
            .iter()
            .filter_map(|m| m.call.as_ref()?.subagent.as_ref())
            .filter(|agent| agent.state == SubagentState::Working)
            .count();
        let said = match working {
            0 => return None,
            1 => tr("1 agent working").to_owned(),
            several => trf("{} agents working", &[&several.to_string()]),
        };
        Some(
            div()
                .debug_selector(|| "agents-working".to_owned())
                .child(said),
        )
    }
}
