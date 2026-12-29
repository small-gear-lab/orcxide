// The cards of the task lists and the line of background work follow Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/renderer/src/components/native-chat/tools/tasks/NativeChatTaskList.tsx
//   src/renderer/src/components/native-chat/tools/tasks/NativeChatBackgroundTasksStatus.tsx
//   src/shared/native-chat/input/task-lists/native-chat-task-list.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The task list of the agent, where it changed and above the field, and what runs in the background.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Plan, Task, TaskStatus};

use super::Chat;
use crate::i18n::{tr, trf};
use crate::structured::Order;
use crate::workbench::Workbench;

fn label(task: &Task) -> &str {
    match (&task.active, task.status) {
        (Some(active), TaskStatus::InProgress) => active,
        _ => &task.content,
    }
}

/// What a list changed against the one before it, in Orca's words. Tasks are told apart by their words.
fn changes(before: &Plan, after: &Plan) -> Vec<(TaskStatus, String)> {
    let mut left: Vec<&Task> = before.tasks.iter().collect();
    let mut changes = Vec::new();
    for task in &after.tasks {
        let Some(at) = left.iter().position(|one| one.content == task.content) else {
            changes.push((task.status, trf("Added {}", &[&task.content])));
            continue;
        };
        let was = left.remove(at);
        let said = if was.status != task.status {
            match task.status {
                TaskStatus::Completed => "Completed {}",
                TaskStatus::InProgress => "Started {}",
                TaskStatus::Skipped => "Skipped {}",
                TaskStatus::Failed => "Failed {}",
                TaskStatus::Pending => "Marked pending: {}",
            }
        } else if was.active != task.active {
            "Updated {}"
        } else {
            continue;
        };
        changes.push((task.status, trf(said, &[label(task)])));
    }
    let gone = |task: &&Task| (task.status, trf("Removed {}", &[&task.content]));
    changes.extend(left.iter().map(gone));
    changes
}

fn line(status: TaskStatus, text: String, struck: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (mark, color) = match status {
        TaskStatus::Completed => ("✔", theme.success),
        TaskStatus::InProgress => ("◉", theme.primary),
        TaskStatus::Skipped => ("⊖", theme.muted_foreground),
        TaskStatus::Failed => ("✕", theme.danger),
        TaskStatus::Pending => ("○", theme.muted_foreground),
    };
    div()
        .flex()
        .gap_2()
        .when(status == TaskStatus::InProgress, |row| {
            row.font_weight(FontWeight::MEDIUM)
        })
        .child(div().text_color(color).child(mark))
        .child(
            div()
                .min_w_0()
                .when(struck, Styled::line_through)
                .child(text),
        )
}

fn list(plan: &Plan, cx: &App) -> Div {
    let rows = plan.tasks.iter().map(|task| {
        let struck = matches!(task.status, TaskStatus::Completed | TaskStatus::Skipped);
        line(task.status, label(task).to_owned(), struck, cx)
    });
    div()
        .flex()
        .flex_col()
        .children(rows)
        .children(plan.tasks.is_empty().then(|| div().child(tr("No tasks"))))
}

fn head(plan: &Plan) -> Div {
    let count = format!("{}/{}", plan.completed(), plan.tasks.len());
    div()
        .flex()
        .gap_2()
        .child(div().font_weight(FontWeight::BOLD).child(tr("Tasks")))
        .child(count)
}

impl Workbench {
    /// The card of the calls from `start` to before `end`, which each changed the list: what they changed together.
    pub(super) fn plan_card(
        chat: &Chat,
        start: usize,
        end: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let of = |index: usize| chat.messages[index].call.as_deref()?.plan.as_deref();
        let Some(plan) = of(end - 1) else {
            return div().into_any_element();
        };
        let before = (0..start).rev().find_map(of);
        let key = format!(
            "plan-{}",
            chat.messages[start].call.as_ref().map_or("", |c| &c.id)
        );
        let open = chat.opened.contains(&key);
        let changed = before.map(|before| {
            let changes = changes(before, plan);
            let none = changes
                .is_empty()
                .then(|| div().opacity(0.6).child(tr("Tasks unchanged")));
            let changes = changes
                .into_iter()
                .map(|(status, text)| line(status, text, false, cx));
            let full = div()
                .id(("full-list", start))
                .debug_selector(move || format!("full-list-{start}"))
                .flex()
                .gap_1()
                .opacity(0.6)
                .cursor_pointer()
                .child(if open { "▾" } else { "▸" })
                .child(tr("Full task list"))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
            div()
                .flex()
                .flex_col()
                .children(changes)
                .children(none)
                .child(full)
        });
        div()
            .debug_selector(move || format!("plan-{start}"))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(head(plan))
            .children((before.is_none() || open).then(|| {
                list(plan, cx).when(before.is_some(), |list| {
                    list.debug_selector(|| "whole-plan".to_owned())
                })
            }))
            .children(changed)
            .children(
                plan.explanation
                    .clone()
                    .map(|why| div().opacity(0.6).child(why)),
            )
            .into_any_element()
    }

    /// Above the field: the list while something of it is left, and what runs in the background.
    pub(super) fn docked(chat: &Chat, cx: &Context<Self>) -> Vec<AnyElement> {
        let fold = |key: &'static str, title: Div, body: Option<Div>| {
            let open = chat.opened.contains(key);
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(key)
                        .debug_selector(move || key.to_owned())
                        .flex()
                        .gap_1()
                        .cursor_pointer()
                        .child(if open { "▾" } else { "▸" })
                        .child(title)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(key, cx))),
                )
                .children(body.filter(|_| open))
                .into_any_element()
        };
        let mut docked = Vec::new();
        let left = chat
            .plan
            .as_ref()
            .filter(|plan| plan.completed() < plan.tasks.len());
        if let Some(plan) = left {
            let body = list(plan, cx)
                .debug_selector(|| "docked-list".to_owned())
                .max_h(px(160.))
                .overflow_hidden()
                .pl_4();
            docked.push(fold("docked-tasks", head(plan), Some(body)));
        }
        if !chat.background.is_empty() {
            let count = chat.background.len().to_string();
            let title = if chat.background.len() == 1 {
                div().child(tr("1 background task"))
            } else {
                div().child(trf("{} background tasks", &[&count]))
            };
            // Only the client of a structured chat of Claude Code can stop one of them.
            let stops =
                chat.kind() == "claude" && crate::structured::marker(&chat.status_file).exists();
            let rows = chat.background.iter().enumerate().map(|(at, one)| {
                let kind = if one.agent {
                    tr("Background agent")
                } else {
                    tr("Background command")
                };
                div()
                    .flex()
                    .gap_2()
                    .child(div().opacity(0.6).child(kind))
                    .child(div().min_w_0().truncate().child(one.label.clone()))
                    .children(one.id.clone().filter(|_| stops).map(|task| {
                        div()
                            .id(("stop-task", at))
                            .debug_selector(move || format!("stop-task-{at}"))
                            .cursor_pointer()
                            .text_color(cx.theme().danger)
                            .child(tr("Stop"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.order_chat(&Order::StopTask(task.clone()), cx);
                            }))
                    }))
            });
            let body = div().flex().flex_col().pl_4().children(rows);
            docked.push(fold("docked-background", title, Some(body)));
        }
        docked
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Plan;
    use serde_json::json;

    use super::changes;

    fn plan(name: &str, todos: &serde_json::Value) -> Plan {
        let dir = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        let file = dir.join("t.jsonl");
        let line = json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "1", "name": "TodoWrite", "input": {"todos": todos}}
        ]}});
        std::fs::write(&file, format!("{line}\n")).expect("write");
        let plan = orcxide_core::chat_window("claude", &file, 10).plan;
        let _ = std::fs::remove_dir_all(dir);
        plan.expect("a list")
    }

    #[test]
    fn a_change_of_a_list_is_told_in_words() {
        let before = plan(
            "plan-before",
            &json!([
                {"content": "a", "status": "pending"},
                {"content": "gone", "status": "pending"},
            ]),
        );
        let after = plan(
            "plan-after",
            &json!([
                {"content": "a", "status": "completed"},
                {"content": "new one", "status": "pending"},
            ]),
        );
        let said: Vec<String> = changes(&before, &after).into_iter().map(|c| c.1).collect();
        assert_eq!(said, ["Completed a", "Added new one", "Removed gone"]);
    }
}
