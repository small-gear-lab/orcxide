// What a permission request shows and how its choices are answered in the terminal follow Orca
// (https://github.com/stablyai/orca), commit 482c3f763:
//   src/renderer/src/components/native-chat/prompts/NativeChatApprovalCard.tsx
//   src/shared/native-chat/input/approvals/native-chat-approval-envelope.ts
//   src/shared/native-chat/input/native-chat-interactive-prompt.ts
//   src/shared/terminal/input/agent-smart-keys.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The permission request of the agent of a chat: what it wants to run or change, and the choices of its prompt.

use std::fs;
use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::ToolCall;
use serde_json::Value;

use super::Chat;
use super::tools::change_card;
use crate::i18n::{tr, trf};
use crate::status::{Status, permission_file};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// The most of an input that is shown, in characters.
const SHOWN: usize = 8_000;

/// What can be pressed in the prompt of the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Choice {
    Allow,
    Always,
    Deny,
}

impl Choice {
    /// The keys the prompt takes: its first choice allows once, its second also what is like it, Escape refuses.
    pub(in crate::workbench) const fn keys(self) -> &'static [u8] {
        match self {
            Self::Allow => b"1",
            Self::Always => b"2",
            Self::Deny => b"\x1b",
        }
    }
}

/// The second choice of the prompt of Claude Code: what it also allows, and for how long.
#[derive(Debug, PartialEq, Eq)]
struct Always {
    for_session: bool,
    allows: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::workbench) struct Approval {
    /// What the hook was given: another request is another text.
    told: String,
    tool: String,
    call: ToolCall,
    /// The command, or else what the call is about.
    detail: String,
    /// The plan that is to be approved.
    plan: Option<String>,
    always: Option<Always>,
    /// The choice is on its way: the request is not shown again.
    answered: bool,
}

fn cut(text: &str) -> String {
    let mut kept: String = text.chars().take(SHOWN).collect();
    if kept.len() < text.len() {
        kept.push('…');
    }
    kept
}

/// What the second choice would add, from the suggestions the hook is given. Without any, the second choice of the
/// prompt is another one.
fn always(suggestions: &Value) -> Option<Always> {
    let suggestions = suggestions.as_array().filter(|all| !all.is_empty())?;
    let mut allows = Vec::new();
    for suggestion in suggestions {
        for rule in suggestion["rules"].as_array().into_iter().flatten() {
            let tool = rule["toolName"].as_str().unwrap_or_default();
            let with = |content| format!("{tool}({content})");
            allows.push(
                rule["ruleContent"]
                    .as_str()
                    .map_or_else(|| tool.to_owned(), with),
            );
        }
        allows.extend(suggestion["mode"].as_str().map(str::to_owned));
        let directories = suggestion["directories"].as_array().into_iter().flatten();
        allows.extend(directories.filter_map(Value::as_str).map(str::to_owned));
    }
    Some(Always {
        for_session: suggestions
            .iter()
            .all(|suggestion| suggestion["destination"] == "session"),
        allows: cut(&allows.join(", ")),
    })
}

pub(in crate::workbench) fn read(told: String) -> Option<Approval> {
    let request: Value = serde_json::from_str(&told).ok()?;
    let tool = request["tool_name"].as_str().filter(|t| !t.is_empty())?;
    let input = &request["tool_input"];
    let call = ToolCall::new("", tool, input);
    let named = ["file_path", "notebook_path", "path", "url", "pattern"]
        .iter()
        .find_map(|key| input[*key].as_str());
    let detail = match (&call.command, named) {
        (Some(command), _) => command.clone(),
        (None, Some(named)) => named.to_owned(),
        (None, None) => input.to_string(),
    };
    // The digits of this prompt do not allow once: the first one also accepts the edits that follow.
    let plan = (tool == "ExitPlanMode").then(|| cut(input["plan"].as_str().unwrap_or_default()));
    Some(Approval {
        tool: tool.to_owned(),
        detail: cut(&detail),
        always: always(&request["permission_suggestions"]).filter(|_| plan.is_none()),
        plan,
        call,
        told,
        answered: false,
    })
}

/// What the agent that reports in `status_file` waits to be allowed now.
pub(in crate::workbench) fn waiting(status_file: &Path) -> Option<String> {
    (Status::read(status_file) == Some(Status::Waiting))
        .then(|| fs::read_to_string(permission_file(status_file)).ok())
        .flatten()
}

/// What answers the card of a request.
pub(in crate::workbench) type Answer =
    std::rc::Rc<dyn Fn(&mut Workbench, Option<Choice>, &mut Window, &mut Context<Workbench>)>;

impl Workbench {
    /// Look for what the agent of the chat asks permission for.
    pub(in crate::workbench) fn read_approval(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let told = waiting(&chat.status_file);
        if told.as_ref() != chat.approval.as_ref().map(|a| &a.told) {
            chat.approval = told.and_then(read);
            cx.notify();
        }
    }

    /// Whether the agent of the chat shows its permission prompt. Of Codex, only what its hook told is known.
    pub(super) fn asks_permission(chat: &Chat) -> bool {
        // What a host asks for is not told here, and a question would take the keys of the prompt for its own.
        chat.host.is_none()
            && Status::read(&chat.status_file) == Some(Status::Waiting)
            && (chat.kind() == "claude" || (chat.kind() == "codex" && chat.approval.is_some()))
    }

    /// Answer the permission prompt with the keys it takes, unless it asks for something else by now.
    pub(in crate::workbench) fn answer_permission(
        &mut self,
        choice: Choice,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.as_ref().filter(|c| Self::asks_permission(c)) else {
            return;
        };
        if waiting(&chat.status_file) != chat.approval.as_ref().map(|a| a.told.clone()) {
            self.read_approval(cx);
            return;
        }
        if let Some(pane) = self.panes.get(&chat.pane) {
            pane.view.read(cx).send_key(choice.keys());
        }
        if let Some(approval) = self.chat.as_mut().and_then(|c| c.approval.as_mut()) {
            approval.answered = true;
            cx.notify();
        }
    }

    /// The request with its choices; nothing once it was answered here.
    pub(super) fn permission_card(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let approval = chat.approval.as_ref();
        if approval.is_some_and(|a| a.answered) {
            return None;
        }
        let answer: Answer = std::rc::Rc::new(|this, choice, window, cx| match choice {
            Some(choice) => this.answer_permission(choice, cx),
            None => this.toggle_chat(window, cx),
        });
        Some(Self::approval_card(approval, "", &answer, cx))
    }

    /// The card of a request. `answer` is given what is chosen, or nothing for "Answer in terminal". `of` tells the
    /// buttons of several cards apart.
    pub(in crate::workbench) fn approval_card(
        approval: Option<&Approval>,
        of: &str,
        answer: &Answer,
        cx: &Context<Self>,
    ) -> Div {
        let title = match approval {
            Some(a) if a.plan.is_some() => tr("Review proposed plan").to_owned(),
            Some(a) => trf("Allow {}?", &[&a.tool]),
            None => tr("The agent asks for permission").to_owned(),
        };
        let choose = |id: &'static str, label: &str, primary: bool, choice: Option<Choice>| {
            let selector = format!("{id}{of}");
            let answer = answer.clone();
            button(
                SharedString::from(selector.clone()),
                label.to_owned(),
                primary,
                cx,
            )
            .debug_selector(move || selector)
            .on_click(cx.listener(move |this, _, window, cx| answer(this, choice, window, cx)))
        };
        let plan = approval.is_some_and(|a| a.plan.is_some());
        let always = approval.and_then(|a| a.always.as_ref());
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .when(!plan, |row| {
                row.child(choose("allow", tr("Allow"), true, Some(Choice::Allow)))
            })
            .when(plan, |row| {
                row.child(choose(
                    "answer-in-terminal",
                    tr("Answer in terminal"),
                    true,
                    None,
                ))
            })
            .children(always.map(|always| {
                let label = if always.for_session {
                    tr("Allow for this session")
                } else {
                    tr("Always allow")
                };
                choose("always", label, false, Some(Choice::Always))
            }))
            .child(choose(
                "deny",
                if plan {
                    tr("Keep planning")
                } else {
                    tr("Deny")
                },
                false,
                Some(Choice::Deny),
            ));
        div()
            .debug_selector(|| "permission".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .children(approval.map(|approval| Self::asked_for(approval, cx)))
            .children(
                always
                    .filter(|always| !always.allows.is_empty())
                    .map(|always| {
                        div()
                            .opacity(0.6)
                            .child(trf("Also allows: {}", &[&always.allows]))
                    }),
            )
            .child(buttons)
    }

    /// The change, the plan or the command.
    fn asked_for(approval: &Approval, cx: &App) -> Stateful<Div> {
        let changes = approval.call.files.iter();
        let text = approval.plan.as_ref().unwrap_or(&approval.detail);
        div()
            .id("permission-detail")
            .max_h(px(256.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .font_family(cx.theme().mono_font_family.clone())
            .when(approval.call.files.is_empty(), |detail| {
                detail.child(text.clone())
            })
            .children(changes.map(|file| change_card(file, cx)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Always, read};

    fn asked(tool: &str, input: &serde_json::Value, more: &serde_json::Value) -> super::Approval {
        let request =
            json!({"tool_name": tool, "tool_input": input, "permission_suggestions": more});
        read(request.to_string()).expect("a request")
    }

    #[test]
    fn a_command_is_shown_whole_with_what_the_second_choice_allows() {
        let command = format!("npm test && {}", "x".repeat(300));
        let suggested = json!([{"type": "addRules", "destination": "localSettings",
            "rules": [{"toolName": "Bash", "ruleContent": "npm test:*"}]}]);
        let approval = asked("Bash", &json!({"command": command}), &suggested);
        assert_eq!(approval.detail, command);
        let allows = "Bash(npm test:*)".to_owned();
        assert_eq!(
            approval.always,
            Some(Always {
                for_session: false,
                allows
            })
        );
    }

    #[test]
    fn an_edit_is_shown_as_its_change_and_without_suggestions_there_is_no_second_choice() {
        let input = json!({"file_path": "a.rs", "old_string": "a", "new_string": "b"});
        let approval = asked("Edit", &input, &json!([]));
        assert_eq!(approval.call.files[0].counts(), (1, 1));
        assert_eq!(approval.always, None);
        let session = json!([{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]);
        let approval = asked("Edit", &input, &session);
        assert!(approval.always.is_some_and(|always| always.for_session));
    }

    #[test]
    fn a_plan_offers_no_digit_and_a_patch_of_codex_is_read() {
        let session = json!([{"destination": "session"}]);
        let approval = asked("ExitPlanMode", &json!({"plan": "1. Do it"}), &session);
        assert_eq!(approval.plan.as_deref(), Some("1. Do it"));
        assert_eq!(approval.always, None);
        let patch = "*** Begin Patch\n*** Add File: b\n+new\n*** End Patch";
        let approval = asked("apply_patch", &json!({"command": patch}), &json!(null));
        assert_eq!(approval.call.files.len(), 1);
    }
}
