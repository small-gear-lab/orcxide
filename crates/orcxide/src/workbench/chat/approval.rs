// What a permission request shows and how its choices are answered in the terminal follow Orca
// (https://github.com/stablyai/orca), commit 482c3f763:
//   src/renderer/src/components/native-chat/prompts/NativeChatApprovalCard.tsx
//   src/renderer/src/components/native-chat/prompts/NativeChatApprovalReplyFooter.tsx (commit ff0a65441)
//   src/renderer/src/components/native-chat/prompts/use-native-chat-approval-decline-words.ts (commit ff0a65441)
//   src/shared/native-chat/input/approvals/native-chat-approval-envelope.ts
//   src/shared/native-chat/input/native-chat-interactive-prompt.ts
//   src/shared/terminal/input/agent-smart-keys.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The permission request of the agent of a chat: what it wants to run or change, and the choices of its prompt.

use crate::workbench::agent_input::{ANSWER_NOT_SENT, Kept};
use crate::workbench::question::Asked;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::ToolCall;
use serde_json::Value;

use super::Chat;
use super::receipts::How;
use super::tools::change_card;
use crate::i18n::{tr, trf};
use crate::status::{Status, permission_file};
use crate::workbench::Workbench;
use crate::workbench::composer::Written;
use crate::workbench::dialog::button;

/// The most of an input that is shown, in characters.
const SHOWN: usize = 8_000;

/// What can be pressed in the prompt of the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Choice {
    Allow,
    /// Allow this and what is like it from now on, when the agent offers that.
    Always,
    Deny,
}

impl Choice {
    /// The keys the prompt takes: its first choice allows once, Escape refuses.
    pub(in crate::workbench) const fn keys(self) -> &'static [u8] {
        match self {
            Self::Allow => b"1",
            Self::Always => b"2",
            Self::Deny => b"\x1b",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::workbench) struct Approval {
    /// What the hook was given: another request is another text.
    told: String,
    tool: String,
    call: ToolCall,
    /// The command, or else what the call is about.
    detail: String,
    /// Why a change of files is asked for, and what it would open.
    note: String,
    /// It can be allowed from now on.
    always: bool,
    /// The plan that is to be approved.
    plan: Option<String>,
    /// The agent takes the choice itself, so that a plan can be approved here too.
    direct: bool,
    /// The page that allowing opens, for an MCP server that asks for one.
    page: Option<String>,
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
    let page = (tool == crate::structured::form::PAGE)
        .then(|| input["url"].as_str().map(str::to_owned))
        .flatten();
    Some(Approval {
        page,
        tool: tool.to_owned(),
        detail: cut(&detail),
        note: cut(input["description"].as_str().unwrap_or_default()),
        plan,
        call,
        always: request["always"] == true,
        direct: request["direct"] == true,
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

/// Where the words typed on the card of a structured chat are kept, so that a reload does not lose them.
fn words_file(status_file: &Path) -> PathBuf {
    status_file.with_extension("words")
}

/// The words that were typed on the card of the request `told`.
fn kept_words(status_file: &Path, told: &str) -> Option<String> {
    let kept = fs::read(words_file(status_file)).ok()?;
    let kept: Value = serde_json::from_slice(&kept).ok()?;
    let same = kept["asked"].as_str() == Some(told);
    let words = same.then(|| kept["words"].as_str()).flatten();
    words.map(str::to_owned)
}

/// The field of a card in which what to do instead is typed, and the watch on it.
pub(super) struct Instead {
    field: Entity<InputState>,
    _watch: Subscription,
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

    /// Give the card of a structured chat its field, while the request takes words.
    pub(in crate::workbench) fn follow_instead(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &self.chat else {
            return;
        };
        let takes = chat.approval.as_ref().filter(|approval| {
            approval.direct
                && approval.page.is_none()
                && !approval.answered
                && crate::structured::marker(&chat.status_file).exists()
        });
        let Some(approval) = takes else {
            if let Some(chat) = &mut self.chat {
                chat.instead = None;
                // Words for a request that is gone are not for the next one, however alike.
                if !permission_file(&chat.status_file).exists() {
                    let _ = fs::remove_file(words_file(&chat.status_file));
                }
            }
            return;
        };
        if chat.instead.is_some() {
            return;
        }
        let agent = if chat.kind() == "codex" {
            "Codex"
        } else {
            "Claude"
        };
        let placeholder = if approval.plan.is_some() {
            trf("Or tell {} what to change…", &[agent])
        } else {
            trf("Or tell {} what to do instead…", &[agent])
        };
        let pane = chat.pane;
        let kept = kept_words(&chat.status_file, &approval.told);
        let field = cx.new(|cx| {
            let field = InputState::new(window, cx).placeholder(placeholder);
            field.default_value(kept.unwrap_or_default())
        });
        // As in Orca, what is typed where the card appeared goes to it, but not the rest of a message being written.
        let message = &chat.composer.input;
        let waits = chat.focus.is_focused(window)
            || message.focus_handle(cx).is_focused(window) && message.read(cx).value().is_empty();
        if waits {
            field.focus_handle(cx).focus(window, cx);
        }
        let watch = cx.subscribe_in(&field, window, move |this, _, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    this.with_chat(pane, |this| this.decline_with_words(window, cx));
                }
                // The buttons follow what is typed.
                InputEvent::Change => {
                    this.with_chat(pane, |this| this.keep_words(cx));
                    cx.notify();
                }
                _ => {}
            }
        });
        if let Some(chat) = &mut self.chat {
            chat.instead = Some(Instead {
                field,
                _watch: watch,
            });
        }
        cx.notify();
    }

    /// Keep what is typed on the card for its request, and drop it once nothing is.
    fn keep_words(&self, cx: &App) {
        let Some(chat) = &self.chat else {
            return;
        };
        let Some((instead, approval)) = chat.instead.as_ref().zip(chat.approval.as_ref()) else {
            return;
        };
        let words = instead.field.read(cx).value();
        let file = words_file(&chat.status_file);
        // Losing them over a reload is all that a failure costs.
        let _ = if words.is_empty() {
            fs::remove_file(file)
        } else {
            let kept = serde_json::json!({"asked": approval.told, "words": words.as_ref()});
            fs::write(file, kept.to_string())
        };
    }

    /// Take back what was typed on the card.
    fn clear_words(&self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.chat.as_ref().and_then(|c| c.instead.as_ref());
        if let Some(field) = field.map(|instead| instead.field.clone()) {
            field.update(cx, |field, cx| field.set_value("", window, cx));
            self.keep_words(cx);
        }
        cx.notify();
    }

    /// Stands for a reload, after which the card gets its field anew.
    #[cfg(test)]
    pub(in crate::workbench) fn reload_instead(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = &mut self.chat {
            chat.instead = None;
        }
        self.follow_instead(window, cx);
        cx.notify();
    }

    /// Refuse the request with what was typed on its card, unless it asks for something else by now.
    fn decline_with_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_ref().filter(|c| Self::asks_permission(c)) else {
            return;
        };
        let words = chat.instead.as_ref().map(|i| i.field.read(cx).value());
        let words = words.unwrap_or_default().trim().to_owned();
        if words.is_empty() {
            return;
        }
        if waiting(&chat.status_file) != chat.approval.as_ref().map(|a| a.told.clone()) {
            self.read_approval(cx);
            return;
        }
        let (pane, kind) = (chat.pane, chat.kind().to_owned());
        if !self.agent_reads(pane, Some(&kind), cx) {
            self.say_not_sent(pane, ANSWER_NOT_SENT, cx);
            return;
        }
        let order = crate::structured::Order::Decline(words.clone());
        let order = serde_json::to_string(&order).unwrap_or_default();
        let keys = Written::Keys(crate::acp::input::told(&order));
        self.write_to(pane, &kind, vec![(Duration::ZERO, keys)], Kept::Answer, cx);
        if let Some(chat) = &mut self.chat {
            let _ = fs::remove_file(words_file(&chat.status_file));
            chat.instead = None;
            if let Some(approval) = &mut chat.approval {
                approval.answered = true;
                let (tool, detail) = (approval.tool.clone(), approval.detail.clone());
                chat.answered(How::Denied, &tool, &detail, Some(words));
            }
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Whether the agent of the chat shows its permission prompt. Of Codex, only what its hook told is known.
    pub(super) fn asks_permission(chat: &Chat) -> bool {
        Status::read(&chat.status_file) == Some(Status::Waiting)
            && (chat.kind() == "claude"
                || (chat.approval.is_some()
                    && (chat.kind() == "codex" || crate::acp::marker(&chat.status_file).exists())))
    }

    /// Whether the agent takes no words now, because a permission prompt or a question stands. A question of Codex
    /// or of a form is asked without a permission prompt.
    pub(in crate::workbench) fn holds_input(chat: &Chat) -> bool {
        Self::asks_permission(chat)
            || chat.asked.as_ref().is_some_and(Asked::blocks)
                && Status::read(&chat.status_file) == Some(Status::Waiting)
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
        let (pane, reader) = (chat.pane, self.reader(Some(chat.kind())));
        let answered = self
            .panes
            .get(&pane)
            .is_some_and(|held| held.view.read(cx).type_to(&reader, choice.keys()));
        if !answered {
            self.say_not_sent(pane, ANSWER_NOT_SENT, cx);
            return;
        }
        if let Some(chat) = self.chat.as_mut()
            && let Some(approval) = &chat.approval
        {
            let how = match choice {
                Choice::Allow => How::Allowed,
                Choice::Always => How::ForSession,
                Choice::Deny => How::Denied,
            };
            let (tool, detail) = (approval.tool.clone(), approval.detail.clone());
            chat.answered(how, &tool, &detail, None);
        }
        if let Some(approval) = self.chat.as_mut().and_then(|c| c.approval.as_mut()) {
            if let Some(page) = approval.page.as_ref().filter(|_| choice == Choice::Allow) {
                cx.open_url(page);
            }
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
            None => this.leave_chat(window, cx),
        });
        let typed = chat.instead.as_ref().map(|instead| {
            let words = !instead.field.read(cx).value().trim().is_empty();
            (instead.field.clone(), words)
        });
        Some(Self::approval_card(approval, "", typed, &answer, cx))
    }

    /// The card of a request. `answer` is given what is chosen, or nothing for "Answer in terminal". `of` tells the
    /// buttons of several cards apart.
    pub(in crate::workbench) fn approval_card(
        approval: Option<&Approval>,
        of: &str,
        instead: Option<(Entity<InputState>, bool)>,
        answer: &Answer,
        cx: &Context<Self>,
    ) -> Div {
        let page = approval.is_some_and(|a| a.page.is_some());
        let title = match approval {
            Some(a) if a.page.is_some() => tr("Sign-in requested").to_owned(),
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
        // The digits of the terminal's own prompt for a plan do more than allow it.
        let in_terminal = plan && !approval.is_some_and(|a| a.direct);
        let typed = instead.as_ref().is_some_and(|(_, words)| *words);
        let buttons = if typed {
            Self::instead_buttons(plan, cx)
        } else {
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .when(!in_terminal, |row| {
                    let label = if page {
                        tr("Open sign-in page")
                    } else {
                        tr("Allow")
                    };
                    row.child(choose("allow", label, true, Some(Choice::Allow)))
                })
                .when(approval.is_some_and(|a| a.always), |row| {
                    let choice = Some(Choice::Always);
                    row.child(choose("allow-always", tr("Always allow"), false, choice))
                })
                .when(in_terminal, |row| {
                    row.child(choose(
                        "answer-in-terminal",
                        tr("Answer in terminal"),
                        true,
                        None,
                    ))
                })
                .child(choose(
                    "deny",
                    if plan {
                        tr("Keep planning")
                    } else if page {
                        tr("Decline")
                    } else {
                        tr("Deny")
                    },
                    false,
                    Some(Choice::Deny),
                ))
        };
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
            .children(instead.map(|(field, words)| {
                div()
                    .debug_selector(|| "instead".to_owned())
                    // As in Orca, Escape takes back typed words first.
                    .capture_action(cx.listener(move |this, _: &Escape, window, cx| {
                        if words {
                            this.clear_words(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(Input::new(&field).small())
            }))
            .child(buttons)
    }

    /// With words typed, the card only sends them or takes them back.
    fn instead_buttons(plan: bool, cx: &Context<Self>) -> Div {
        let label = if plan {
            tr("Send and keep planning")
        } else {
            tr("Deny and send")
        };
        let send = button("deny-and-send", label.to_owned(), true, cx)
            .debug_selector(|| "deny-and-send".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.decline_with_words(window, cx)));
        let cancel = button("cancel-words", tr("Cancel").to_owned(), false, cx)
            .debug_selector(|| "cancel-words".to_owned())
            // The key stands beside the word, as in Orca; under it the two buttons are not of one height.
            .flex()
            .items_center()
            .gap_1p5()
            .child(div().text_xs().opacity(0.7).child(tr("Esc")))
            .on_click(cx.listener(|this, _, window, cx| this.clear_words(window, cx)));
        div().flex().flex_wrap().gap_2().child(send).child(cancel)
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
            .when(
                !approval.call.files.is_empty() && !approval.note.is_empty(),
                |detail| detail.child(approval.note.clone()),
            )
            .children(
                changes
                    .enumerate()
                    .map(|(n, file)| change_card(&format!("asked-{n}"), file, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::read;

    fn asked(tool: &str, input: &serde_json::Value) -> super::Approval {
        let request = json!({"tool_name": tool, "tool_input": input});
        read(request.to_string()).expect("a request")
    }

    #[test]
    fn a_command_is_shown_whole() {
        let command = format!("npm test && {}", "x".repeat(300));
        let approval = asked("Bash", &json!({"command": command}));
        assert_eq!(approval.detail, command);
    }

    #[test]
    fn an_edit_is_shown_as_its_change() {
        let input = json!({"file_path": "a.rs", "old_string": "a", "new_string": "b"});
        let approval = asked("Edit", &input);
        assert_eq!(approval.call.files[0].counts(), (1, 1));
    }

    #[test]
    fn a_change_of_files_of_codex_is_shown_with_what_it_opens() {
        let patch = "*** Update File: a\n@@ -1 +1 @@\n-x\n+y\n*** Add File: b\n+new\n";
        let input = json!({"command": patch, "description": "Write access: /w"});
        let approval = asked("apply_patch", &input);
        assert_eq!(approval.call.files.len(), 2);
        assert_eq!(approval.call.files[0].counts(), (1, 1));
        assert_eq!(approval.note, "Write access: /w");
    }

    #[test]
    fn a_plan_offers_no_digit_and_a_patch_of_codex_is_read() {
        let approval = asked("ExitPlanMode", &json!({"plan": "1. Do it"}));
        assert_eq!(approval.plan.as_deref(), Some("1. Do it"));
        let patch = "*** Begin Patch\n*** Add File: b\n+new\n*** End Patch";
        let approval = asked("apply_patch", &json!({"command": patch}));
        assert_eq!(approval.call.files.len(), 1);
    }
}
