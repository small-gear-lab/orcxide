// The rows of a started worker, a follow-up and a hand-off follow Orca (https://github.com/stablyai/orca), commit
// ac959917bc5a:
//   src/renderer/src/components/native-chat/messages/rows/NativeChatAgentMessageCard.tsx
//   src/renderer/src/components/native-chat/messages/rows/agent-message-row-lead.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the agent of a chat gave to another agent, as one row that opens: a worker it started, the next task of one
//! that finished, and a job it handed to a bot. The row stands for the command that did it.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{AGENTS, Message, ToolCall as Call};

use super::{Chat, rows};
use crate::i18n::tr;
use crate::workbench::Workbench;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Started,
    FollowUp,
    HandedOff,
}

/// What one command gave away.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Given {
    kind: Kind,
    /// The Dispatch of a worker.
    dispatch: Option<String>,
    /// The agent or bot that took it, as the command names it.
    to: String,
    body: String,
}

/// The words of a shell command, its quotes taken off. Enough for what an agent writes around its flags.
pub(super) fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let word = word.get_or_insert_default();
                word.extend(chars.by_ref().take_while(|&c| c != '\''));
            }
            '"' => {
                let word = word.get_or_insert_default();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        c => word.push(c),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(c) => word.get_or_insert_default().push(c),
            },
            // What follows is another command.
            ';' | '|' | '&' | '\n' => {
                words.extend(word.take());
                words.push(";".to_owned());
            }
            c if c.is_whitespace() => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

fn flag<'a>(words: &'a [String], name: &str) -> Option<&'a str> {
    let long = format!("--{name}");
    let equals = format!("--{name}=");
    words.iter().enumerate().find_map(|(at, word)| {
        word.strip_prefix(&equals).or_else(|| {
            let next = words.get(at + 1).filter(|_| *word == long);
            next.map(String::as_str)
        })
    })
}

/// The first Dispatch id after `lead` in what a command answered.
fn id_after<'a>(output: &'a str, lead: &str) -> Option<&'a str> {
    let at = output.find(lead)? + lead.len();
    let rest = &output[at..];
    let id = rest.find("ctx_")?;
    // Only spaces, a colon and quotes stand between.
    if !rest[..id].chars().all(|c| " :\"".contains(c)) {
        return None;
    }
    let end = rest[id..]
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .map_or(rest.len(), |end| id + end);
    Some(&rest[id..end])
}

/// What `call` gave to another agent, once it succeeded in it.
pub(super) fn given(call: &Call) -> Option<Given> {
    let (command, output) = (call.command.as_deref()?, call.output.as_deref()?);
    if call.failed || !command.contains("orchestration") {
        return None;
    }
    let words = words(command);
    let at = words.iter().position(|word| word == "orchestration")?;
    let verb = words.get(at + 1)?.as_str();
    let words = &words[at + 2..];
    let words = &words[..words.iter().position(|w| w == ";").unwrap_or(words.len())];
    let dispatch = id_after(output, "Started ").or_else(|| id_after(output, "\"dispatchId\""));
    let spec = flag(words, "spec").or_else(|| flag(words, "task-title"));
    let spoken = || {
        let body = flag(words, "body").or_else(|| flag(words, "subject"));
        body.unwrap_or_default().to_owned()
    };
    match verb {
        "worker-start" => Some(Given {
            kind: Kind::Started,
            dispatch: Some(dispatch?.to_owned()),
            to: flag(words, "agent").unwrap_or_default().to_owned(),
            body: spec.unwrap_or_default().to_owned(),
        }),
        "send" => {
            let to = flag(words, "to")?;
            if output.contains("Follow-up of ") || output.contains("\"followUpOf\"") {
                return Some(Given {
                    kind: Kind::FollowUp,
                    dispatch: Some(dispatch?.to_owned()),
                    to: String::new(),
                    body: spoken(),
                });
            }
            let bot = to.strip_prefix("bot:")?;
            let handed = flag(words, "type") == Some("handoff")
                && (output.contains("Sent to ") || output.contains("\"bot\""));
            handed.then(|| Given {
                kind: Kind::HandedOff,
                dispatch: None,
                to: bot.to_owned(),
                body: spoken(),
            })
        }
        _ => None,
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

impl Workbench {
    /// The row of a call that gave work to another agent. `None` for any other call.
    pub(super) fn given_row(
        chat: &Chat,
        index: usize,
        message: &Message,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let call = message.call.as_deref()?;
        let given = given(call)?;
        // What the dock of the workers knows of it says more than the command.
        let worker = given
            .dispatch
            .as_deref()
            .and_then(|id| chat.workers.row(id));
        let agent = worker.map_or(given.to.as_str(), |row| row.agent.as_str());
        let name = AGENTS
            .iter()
            .find(|known| known.id == agent)
            .map_or(agent, |known| known.name);
        let name = if name.is_empty() {
            tr("an agent")
        } else {
            name
        };
        let lead = match given.kind {
            Kind::Started => tr("Started"),
            Kind::FollowUp => tr("Follow-up"),
            Kind::HandedOff => tr("Handed off"),
        };
        let preview = worker.map_or_else(|| first_line(&given.body), |row| row.title.clone());
        let key = format!("given-{}", call.id);
        let open = chat.opened.contains(&key);
        let body = given.body;
        Some(
            div()
                .debug_selector(move || format!("given-{index}"))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(("given", index))
                        .flex()
                        .gap_2()
                        .min_w_0()
                        .cursor_pointer()
                        .text_color(cx.theme().muted_foreground)
                        .child(div().flex_none().child(lead))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .child(name.to_owned()),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(preview))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx))),
                )
                .when(open && !body.is_empty(), |row| {
                    let noting = Self::noting(chat.pane, cx);
                    row.child(rows::words(index * 16 + 14, &body, noting))
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::ToolCall as Call;
    use serde_json::json;

    use super::{Given, Kind, given};

    fn call(command: &str, output: &str) -> Call {
        let mut call = Call::new("1", "Bash", &json!({"command": command}));
        call.output = Some(output.to_owned());
        call
    }

    #[test]
    fn a_start_a_follow_up_and_a_hand_off_are_read_from_their_commands() {
        let started = given(&call(
            "\"$ORCXIDE_CLI\" orchestration worker-start --agent claude --spec 'Fix it\nand test'",
            "Started ctx_ab12 for task_1 in term_3 [ready]",
        ));
        assert_eq!(
            started,
            Some(Given {
                kind: Kind::Started,
                dispatch: Some("ctx_ab12".to_owned()),
                to: "claude".to_owned(),
                body: "Fix it\nand test".to_owned(),
            })
        );
        let next = given(&call(
            "orcxide orchestration send --to dispatch:ctx_ab12 --subject \"Now the docs\" --json",
            "{\"result\":{\"dispatchId\":\"ctx_cd34\",\"followUpOf\":\"ctx_ab12\"}}",
        ))
        .expect("a follow-up");
        assert_eq!(
            (next.kind, next.dispatch.as_deref(), next.body.as_str()),
            (Kind::FollowUp, Some("ctx_cd34"), "Now the docs")
        );
        let handed = given(&call(
            "orcxide orchestration send --to bot:Scout --type handoff --subject s --body 'Yours'",
            "Sent to Scout. The window of orcxide types it into the Home Chat.",
        ))
        .expect("a hand-off");
        assert_eq!(
            (handed.kind, handed.to.as_str(), handed.body.as_str()),
            (Kind::HandedOff, "Scout", "Yours")
        );
        // Mail is not work, and a command that failed gave nothing.
        let mail = call(
            "orcxide orchestration send --to run:r --subject s",
            "Sent msg_1",
        );
        assert_eq!(given(&mail), None);
        let mut failed = call(
            "orcxide orchestration worker-start --agent claude --spec x",
            "Started ctx_1",
        );
        failed.failed = true;
        assert_eq!(given(&failed), None);
    }
}
