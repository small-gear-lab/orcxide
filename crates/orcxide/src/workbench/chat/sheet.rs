// The own view of a sub-agent follows Orca (https://github.com/stablyai/orca), commit 520eb2c0f4:
//   src/renderer/src/components/native-chat/subagents/NativeChatSubagentSheet.tsx
//   src/renderer/src/components/native-chat/subagents/NativeChatSubagentSheetHeader.tsx
//   src/renderer/src/components/native-chat/subagents/NativeChatStructuredSubagentStop.tsx
//   src/renderer/src/components/native-chat/subagents/native-chat-subagent-switcher-items.ts
//   src/shared/native-chat/transcript/subagents/native-chat-subagent-items.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A sub-agent's own chat, which fills the place of the conversation.

use std::collections::{HashMap, HashSet};

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Message, Subagent, SubagentState};

use super::{Chat, subagents};
use crate::i18n::{tr, trf};
use crate::structured::Order;
use crate::workbench::Workbench;

/// What is open over the conversation, and what is known to stop it.
#[derive(Default)]
pub(in crate::workbench) struct Sheet {
    /// The call that started the sub-agent whose chat is open.
    pub(super) open: Option<String>,
    /// The calls of the sub-agents that run, each with the name it is stopped by.
    tasks: Vec<(String, String)>,
    /// The calls of those that were told to stop and have not ended.
    stopping: HashSet<String>,
    pub(super) scroll: ScrollHandle,
}

impl Sheet {
    pub(in crate::workbench) fn told(&mut self, tasks: Vec<(String, String)>) {
        self.stopping
            .retain(|call| tasks.iter().any(|(running, _)| running == call));
        self.tasks = tasks;
    }

    /// The sub-agent that `call` started was told to stop.
    pub(in crate::workbench) fn stops(&self, call: &str) -> bool {
        self.stopping.contains(call)
    }

    /// Keep the end in sight of a reader who is there, before new steps are drawn.
    pub(super) fn follow(&self) {
        let at_end = self.scroll.offset().y <= px(2.) - self.scroll.max_offset().y;
        if self.open.is_some() && at_end {
            self.scroll.scroll_to_bottom();
        }
    }
}

/// A sub-agent of the conversation, and where it stands among them.
pub(super) struct Listed<'a> {
    pub(super) id: &'a str,
    /// The one that started it; none for those of the main agent.
    parent: Option<&'a str>,
    depth: usize,
    pub(super) agent: &'a Subagent,
}

/// Every sub-agent, those that one started right under it.
pub(super) fn listed(messages: &[Message]) -> Vec<Listed<'_>> {
    fn add<'a>(
        messages: &'a [Message],
        parent: Option<&'a str>,
        depth: usize,
        into: &mut Vec<Listed<'a>>,
    ) {
        for call in messages.iter().filter_map(|m| m.call.as_deref()) {
            let Some(agent) = call.subagent.as_deref() else {
                continue;
            };
            into.push(Listed {
                id: &call.id,
                parent,
                depth,
                agent,
            });
            add(&agent.steps, Some(&call.id), depth + 1, into);
        }
    }
    let mut listed = Vec::new();
    add(messages, None, 0, &mut listed);
    listed
}

/// The names of `agents` as a list shows them: a name that repeats gets a number.
fn names(agents: &[Listed<'_>]) -> Vec<String> {
    let base: Vec<&str> = agents
        .iter()
        .map(|one| match (&*one.agent.description, &*one.agent.kind) {
            ("", "") => tr("Subagent"),
            ("", kind) => kind,
            (said, _) => said,
        })
        .collect();
    numbered(&base)
}

fn numbered(labels: &[&str]) -> Vec<String> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for label in labels {
        *count.entry(label).or_default() += 1;
    }
    let mut claimed: HashSet<String> = HashSet::new();
    labels
        .iter()
        .map(|&base| {
            let mut label = base.to_owned();
            if count[base] > 1 && claimed.contains(&label) {
                let mut ordinal = 2;
                while labels.contains(&label.as_str()) || claimed.contains(&label) {
                    label = format!("{base} {ordinal}");
                    ordinal += 1;
                }
            }
            claimed.insert(label.clone());
            label
        })
        .collect()
}

impl Workbench {
    /// Open the chat of the sub-agent that `call` started, or go back to the main agent.
    pub(super) fn open_subagent(
        &mut self,
        call: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        chat.sheet.open = call;
        if chat.sheet.open.is_some() {
            chat.sheet.scroll.scroll_to_bottom();
            // Where Escape is heard, as the message box is not there.
            window.focus(&chat.focus, cx);
        } else {
            let input = chat.composer.input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn stop_subagent(&mut self, call: &str, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let Some((_, task)) = chat.sheet.tasks.iter().find(|(of, _)| of == call) else {
            return;
        };
        let order = Order::StopTask(task.clone());
        chat.sheet.stopping.insert(call.to_owned());
        self.order_chat(&order, cx);
        cx.notify();
    }

    /// The chat of the open sub-agent; none when none is open, or the one that was is gone.
    pub(super) fn subagent_sheet(&self, chat: &Chat, cx: &Context<Self>) -> Option<AnyElement> {
        let open = chat.sheet.open.as_deref()?;
        let agents = listed(&chat.messages);
        let names = names(&agents);
        let at = agents.iter().position(|one| one.id == open)?;
        let one = &agents[at];
        let steps = one
            .agent
            .steps
            .iter()
            .enumerate()
            .map(|(step, said)| Self::subagent_step(chat, one.id, step, said, cx));
        let body = div()
            .id("subagent-steps")
            .debug_selector(|| "subagent-steps".to_owned())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .overflow_y_scroll()
            .track_scroll(&chat.sheet.scroll)
            .children(steps);
        // What waits for an answer may be the sub-agent's, and is answered from here too.
        let permission = !chat.blocking_question() && Self::asks_permission(chat);
        let question = chat
            .asked
            .as_ref()
            .and_then(|asked| self.question_view(asked, cx));
        let facts = (!one.agent.kind.is_empty()).then(|| one.agent.kind.clone());
        let read_only = div()
            .debug_selector(|| "subagent-read-only".to_owned())
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .child(div().text_sm().child(tr("Read-only")))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr("You can’t message a subagent")),
                    ),
            )
            .children(facts.map(|facts| div().truncate().child(facts)));
        Some(
            div()
                .debug_selector(|| "subagent-sheet".to_owned())
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(Self::sheet_header(chat, &agents, &names, at, cx))
                .child(body)
                .children(
                    permission
                        .then(|| Self::permission_card(chat, cx))
                        .flatten(),
                )
                .children(question)
                .child(read_only)
                .into_any_element(),
        )
    }

    /// Back, a switcher over every sub-agent, its state, Stop and Close.
    fn sheet_header(
        chat: &Chat,
        agents: &[Listed<'_>],
        names: &[String],
        at: usize,
        cx: &Context<Self>,
    ) -> Div {
        let one = &agents[at];
        let parent = one
            .parent
            .and_then(|parent| agents.iter().position(|other| other.id == parent));
        let to = parent.map(|parent| agents[parent].id.to_owned());
        let back = parent.map_or_else(|| tr("Main agent").to_owned(), |at| names[at].clone());
        let entries: Vec<(Option<String>, String)> = agents
            .iter()
            .zip(names)
            .map(|(other, name)| {
                let indent = "\u{2003}".repeat(other.depth);
                let state = subagents::state(other.agent);
                (
                    Some(other.id.to_owned()),
                    format!("{indent}{name} · {state}"),
                )
            })
            .collect();
        let workbench = cx.weak_entity();
        let current = one.id.to_owned();
        let switcher = Button::new("subagent-switcher")
            .debug_selector(|| "subagent-switcher".to_owned())
            .ghost()
            .xsmall()
            .label(format!("{} ▾", names[at]))
            .dropdown_menu(move |mut menu, _, _| {
                let main = (None, tr("Main agent").to_owned());
                for (number, (id, label)) in std::iter::once(&main).chain(&entries).enumerate() {
                    let (workbench, id) = (workbench.clone(), id.clone());
                    let checked = id.as_deref() == Some(&*current);
                    let item = PopupMenuItem::new(label.clone()).checked(checked);
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.open_subagent(id.clone(), window, cx);
                        });
                    }));
                    if number == 0 {
                        menu = menu.separator();
                    }
                }
                menu
            });
        let call = one.id.to_owned();
        let stoppable = one.agent.state == SubagentState::Working
            && chat.sheet.tasks.iter().any(|(of, _)| *of == call);
        let stopping = chat.sheet.stops(&call);
        let stop = stoppable.then(|| {
            let label = if stopping { "Stopping…" } else { "Stop" };
            Button::new("subagent-stop")
                .debug_selector(|| "subagent-stop".to_owned())
                .outline()
                .xsmall()
                .label(tr(label))
                .disabled(stopping)
                .on_click(cx.listener(move |this, _, _, cx| this.stop_subagent(&call, cx)))
        });
        let backed = trf("Back to {}", &[&back]);
        div()
            .flex()
            .items_center()
            .gap_2()
            .pb_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("subagent-back")
                    .debug_selector(|| "subagent-back".to_owned())
                    .ghost()
                    .xsmall()
                    .label("←")
                    .tooltip(backed)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_subagent(to.clone(), window, cx);
                    })),
            )
            .child(div().flex_1().min_w_0().flex().child(switcher))
            .child(
                div()
                    .text_xs()
                    .opacity(0.6)
                    .child(subagents::state(one.agent)),
            )
            .children(stop)
            .child(
                Button::new("subagent-close")
                    .debug_selector(|| "subagent-close".to_owned())
                    .ghost()
                    .xsmall()
                    .label(tr("Close"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_subagent(None, window, cx);
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::numbered;

    #[test]
    fn a_name_that_repeats_gets_a_number() {
        assert_eq!(
            numbered(&["Look", "Read", "Look", "Look 2", "Look"]),
            ["Look", "Read", "Look 3", "Look 2", "Look 4"]
        );
    }
}
