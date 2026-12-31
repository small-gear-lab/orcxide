// The sub-agents of a chat and their words follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/subagents/NativeChatSubagentRun.tsx
//   src/renderer/src/components/native-chat/subagents/NativeChatSubagentHead.tsx
// The time it was at work and its tokens follow src/renderer/src/components/native-chat/subagents/NativeChatSubagentChip.tsx
// at commit 2f0351315a94.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A sub-agent in the chat: one line for what it was asked, which opens to what it does.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Message, Subagent, SubagentState};

use super::{Chat, meters, progress, rows, sheet, tools};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// What a row of a sub-agent opens to: what it does while it works, and then what came of it.
fn detail(agent: &Subagent) -> Option<String> {
    let mut steps = agent.steps.iter().rev();
    if agent.state == SubagentState::Working {
        let last = steps.find(|step| !step.from_user)?;
        return Some(if last.tool {
            tools::title(last)
        } else {
            last.text.clone()
        });
    }
    steps
        .find(|step| !step.from_user && step.said())
        .map(|step| step.text.clone())
}

/// How long it has been at work, up to `now` while it works, and its tokens; what is not known is left out.
fn figures(agent: &Subagent, now: i64) -> String {
    let end = if agent.state == SubagentState::Working {
        Some(now)
    } else {
        agent.ended
    };
    let lasted = agent.began.zip(end);
    let lasted = lasted.map(|(began, end)| progress::duration(end - began));
    let tokens = agent.tokens.filter(|&tokens| tokens > 0);
    let tokens = tokens.map(|count| trf("{} tokens", &[&meters::tokens(count)]));
    let said = lasted.into_iter().chain(tokens);
    said.fold(String::new(), |said, figure| said + " · " + &figure)
}

pub(super) fn state(agent: &Subagent) -> &'static str {
    tr(match agent.state {
        SubagentState::Working => "working",
        SubagentState::Completed => "completed",
        SubagentState::Failed => "failed",
    })
}

impl Workbench {
    /// The row of a sub-agent: it opens to what it does, or what came of it, with the way into its own chat.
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
        let said = detail(agent);
        let call = id.to_owned();
        let head = div()
            .id(ElementId::Name(format!("subagent-{id}").into()))
            .debug_selector(move || format!("subagent-{index}"))
            .flex()
            .gap_2()
            .cursor_pointer()
            .child(if open { "▾" } else { "▸" })
            .child(div().min_w_0().truncate().child(title))
            .child(div().opacity(0.6).child(agent.kind.clone()))
            .child(div().opacity(0.6).child(format!(
                "{} · {count}{}",
                state(agent),
                figures(agent, progress::now())
            )))
            .on_click(cx.listener({
                // With nothing to say of it, the row goes there.
                let (said, call) = (said.is_some(), call.clone());
                move |this, _, window, cx| {
                    if said {
                        this.toggle_row(&key, cx);
                    } else {
                        this.open_subagent(Some(call.clone()), window, cx);
                    }
                }
            }));
        let details = said.filter(|_| open).map(|said| {
            let number = index.wrapping_mul(977).wrapping_add(1);
            let opens = Button::new(ElementId::Name(format!("open-{id}").into()))
                .debug_selector(move || format!("subagent-open-{index}"))
                .link()
                .xsmall()
                .label(tr("Open"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_subagent(Some(call.clone()), window, cx);
                }));
            div()
                .debug_selector(|| "subagent-details".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .max_h(px(320.))
                .overflow_hidden()
                .pl_4()
                .border_l_1()
                .border_color(cx.theme().border)
                .child(rows::words(number, &said, Self::noting(chat.pane, cx)))
                .child(div().flex().justify_end().child(opens))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .children(details)
            .into_any_element()
    }

    /// A step of a sub-agent: what was said to or by it, or a call, which opens as those of the chat do.
    pub(super) fn subagent_step(
        chat: &Chat,
        id: &str,
        at: usize,
        step: &Message,
        cx: &Context<Self>,
    ) -> AnyElement {
        let key = format!("step-{id}-{at}");
        if let Some(call) = step.call.as_deref()
            && let Some(agent) = call.subagent.as_deref()
        {
            return Self::subagent_row(chat, at, &call.id, agent, cx);
        }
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
        let open = chat.opened.contains(&key);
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
        let working = sheet::listed(&chat.messages)
            .iter()
            .filter(|one| one.agent.state == SubagentState::Working)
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
