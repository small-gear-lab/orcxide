// Buttons for the approvals and questions of the agent follow Orca (https://github.com/stablyai/orca), commit
// b776a4d281:
//   src/main/external-conversations/connector-prompt-cards.ts
//   src/main/external-conversations/external-conversation-chat-prompts.ts
//   src/main/telegram/telegram-prompt-format.ts
//   src/main/lark/lark-cards.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the agent of a chat that a message woke asks its owner, with a button for each answer in Telegram and
//! Feishu / Lark.

use std::fs;
use std::path::Path;
use std::sync::PoisonError;
use std::thread;
use std::time::Duration;

use orcxide_core::{Answer, Stroke, claude_strokes, questions_of, redact_secrets};
use serde_json::Value;

use super::super::{App, Card, Conversation, Offered, Prompt, Target};
use super::{Bridge, Channel, state};
use crate::status::{permission_file, question_file};

/// The most of a label of a button, and of the input of a tool that is shown.
const LABEL: usize = 64;
const SUMMARY: usize = 1000;
/// Between the keys of an answer, for the selector of the agent to draw.
const BETWEEN_STEPS: Duration = Duration::from_millis(1000);

const GONE: &str = "This prompt is no longer pending.";

/// What an agent that waits asks, when buttons can answer it.
struct Asks {
    /// What the hook kept, by which it is told whether this is still asked.
    kept: String,
    card: Card,
}

/// A press of a button of a prompt.
pub struct Tap<'a> {
    pub number: u64,
    pub index: usize,
    pub person: &'a str,
    pub name: &'a str,
    pub chat: &'a str,
    /// Names the press, to answer it.
    pub press: &'a str,
}

fn cut(text: &str, most: usize) -> String {
    let mut chars = text.chars();
    let mut kept: String = chars.by_ref().take(most).collect();
    if chars.next().is_some() {
        kept.push('…');
    }
    kept
}

/// What the agent that reports to `status` asks now; none where it is answered on the computer only: several
/// questions, several choices, or nothing to choose.
fn asks(status: &Path) -> Option<Asks> {
    if let Ok(kept) = fs::read_to_string(question_file(status)) {
        let questions = questions_of(&serde_json::from_str(&kept).ok()?);
        let [question] = questions.as_slice() else {
            return None;
        };
        if question.several || question.choices.is_empty() {
            return None;
        }
        let mut body = redact_secrets(&question.text);
        let mut labels: Vec<String> = question
            .choices
            .iter()
            .map(|(label, _)| redact_secrets(label))
            .collect();
        // A button cuts a long choice, so the message lists them all in full.
        if labels.iter().any(|label| label.chars().count() > LABEL) {
            for (at, label) in labels.iter_mut().enumerate() {
                *label = format!("{}. {label}", at + 1);
            }
            body = format!("{body}\n\n{}", labels.join("\n"));
        }
        let text = if question.header.is_empty() {
            body.clone()
        } else {
            format!("{}\n\n{body}", redact_secrets(&question.header))
        };
        let title = if question.header.is_empty() {
            "Question".to_owned()
        } else {
            redact_secrets(&question.header)
        };
        return Some(Asks {
            kept,
            card: Card {
                title,
                body,
                text,
                labels,
                approval: false,
            },
        });
    }
    let kept = fs::read_to_string(permission_file(status)).ok()?;
    let asked: Value = serde_json::from_str(&kept).ok()?;
    let tool = redact_secrets(asked["tool_name"].as_str()?);
    let input = &asked["tool_input"];
    let summary = input["command"]
        .as_str()
        .or_else(|| input["file_path"].as_str())
        .map_or_else(
            || {
                if input.is_null() {
                    String::new()
                } else {
                    input.to_string()
                }
            },
            str::to_owned,
        );
    let summary = cut(&redact_secrets(&summary), SUMMARY);
    let text = if summary.is_empty() {
        format!("Approve {tool}?")
    } else {
        format!("{tool}\n\n{summary}")
    };
    Some(Asks {
        kept,
        card: Card {
            title: format!("Approve {tool}"),
            body: summary,
            text,
            labels: vec!["Allow".to_owned(), "Deny".to_owned()],
            approval: true,
        },
    })
}

/// The keys by which the prompt takes the choice at `index`.
fn strokes(prompt: &Prompt, index: usize) -> Vec<Vec<u8>> {
    if prompt.approval {
        // The first choice of the dialog allows once; Escape refuses.
        let keys: &[u8] = if index == 0 { b"1" } else { b"\x1b" };
        return vec![keys.to_vec()];
    }
    let asked = serde_json::from_str(&prompt.kept).unwrap_or_default();
    let answer = Answer {
        chosen: vec![index],
        other: String::new(),
    };
    claude_strokes(&questions_of(&asked), &[answer])
        .into_iter()
        .filter_map(|stroke| match stroke {
            Stroke::Keys(keys) => Some(keys),
            Stroke::Text(_) => None,
        })
        .collect()
}

impl Bridge {
    /// Post what the agent asks with buttons; whether it was posted.
    pub(super) fn offer_prompt(
        &self,
        folder: &str,
        app: App,
        account: &str,
        conversation: &Conversation,
        status: &Path,
        channel: &dyn Channel,
    ) -> bool {
        let Some(asks) = asks(status) else {
            return false;
        };
        let number = self.connections.update(folder, app, account, |c| {
            c.offers += 1;
            c.offers
        });
        let Ok(Some(number)) = number else {
            return false;
        };
        let posted = channel.prompt(&conversation.target, number, &asks.card);
        // Kept also when it could not be posted, so that it is told of in words and only once.
        let message = posted.unwrap_or_else(|error| {
            eprintln!("orcxide: chat app: {error}");
            None
        });
        let sent = message.is_some();
        let offered = Offered {
            number,
            conversation: conversation.id.clone(),
            labels: asks.card.labels,
            question: asks.card.text,
            chosen: !sent,
            prompt: Some(Prompt {
                kept: asks.kept,
                approval: asks.card.approval,
                title: asks.card.title,
                message: message.unwrap_or_default(),
            }),
        };
        let kept = self.connections.update(folder, app, account, |c| {
            c.offered.push(offered);
            let extra = c.offered.len().saturating_sub(50);
            c.offered.drain(..extra);
        });
        sent && kept.is_ok()
    }

    /// Take the buttons from the prompts of a conversation that are no longer asked; whether the agent asks
    /// something other than the last of them.
    pub(super) fn retire_prompts(
        &self,
        folder: &str,
        app: App,
        account: &str,
        conversation: &Conversation,
        channel: &dyn Channel,
    ) -> bool {
        let Some(running) = &conversation.running else {
            return false;
        };
        let now = state(&running.status);
        let waits = self.agents.runs(running) && now == "waiting";
        let Some(connection) = self.connections.of(folder, app) else {
            return false;
        };
        let asked = waits.then(|| asks(&running.status)).flatten();
        let mine = |o: &&Offered| o.conversation == conversation.id && o.prompt.is_some();
        let last = connection.offered.iter().rfind(mine);
        let another = asked.as_ref().is_some_and(|asked| {
            last.and_then(|o| o.prompt.as_ref())
                .is_some_and(|prompt| prompt.kept != asked.kept)
        });
        for offered in connection.offered {
            let Some(prompt) = offered.prompt.as_ref() else {
                continue;
            };
            if offered.chosen || offered.conversation != conversation.id {
                continue;
            }
            if asked.as_ref().is_some_and(|asks| asks.kept == prompt.kept) {
                continue;
            }
            // An agent that works again was answered on the computer.
            let why = if now == "working" {
                "✓ Answered in orcxide"
            } else {
                GONE
            };
            self.close_prompt(
                folder,
                app,
                account,
                &conversation.target,
                &offered,
                why,
                channel,
            );
        }
        another
    }

    #[allow(clippy::too_many_arguments)]
    fn close_prompt(
        &self,
        folder: &str,
        app: App,
        account: &str,
        target: &Target,
        offered: &Offered,
        status: &str,
        channel: &dyn Channel,
    ) {
        let kept = self.connections.update(folder, app, account, |c| {
            if let Some(one) = c.offered.iter_mut().find(|o| o.number == offered.number) {
                one.chosen = true;
            }
        });
        if let Err(error) = kept {
            eprintln!("orcxide: chat app: {error}");
        }
        if let Some(prompt) = &offered.prompt {
            let text = format!("{}\n\n{status}", offered.question);
            channel.retire(target, &prompt.message, &prompt.title, &text, status);
        }
    }

    /// A button of a prompt was pressed: the agent is answered, if it still asks the same.
    pub fn answered(
        &self,
        folder: &str,
        app: App,
        account: &str,
        tap: &Tap,
        channel: &dyn Channel,
    ) -> Result<(), String> {
        let _turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let connection = self.connections.of(folder, app);
        let connection = connection.filter(|c| c.account == account);
        let found = connection.as_ref().and_then(|connection| {
            let offered = connection.offered.iter().find(|o| o.number == tap.number)?;
            let prompt = offered.prompt.as_ref()?;
            let label = offered.labels.get(tap.index)?;
            let conversation = connection
                .conversations
                .iter()
                .find(|c| c.id == offered.conversation)?;
            (conversation.target.chat == tap.chat).then_some((offered, prompt, label, conversation))
        });
        let Some((offered, prompt, label, conversation)) = found else {
            channel.answer_press(tap.press, Some(GONE));
            return Ok(());
        };
        if connection
            .as_ref()
            .and_then(|c| c.role(tap.person))
            .is_none()
        {
            let refused = "Only the bot\u{2019}s owner and people they added can answer this. Ask the owner to add you.";
            channel.answer_press(tap.press, Some(refused));
            return Ok(());
        }
        if offered.chosen {
            channel.answer_press(tap.press, Some("Already answered."));
            return Ok(());
        }
        let running = conversation.running.as_ref().filter(|running| {
            self.agents.runs(running)
                && state(&running.status) == "waiting"
                && asks(&running.status).is_some_and(|asks| asks.kept == prompt.kept)
        });
        let target = &conversation.target;
        let Some(running) = running else {
            channel.answer_press(tap.press, Some(GONE));
            self.close_prompt(folder, app, account, target, offered, GONE, channel);
            return Ok(());
        };
        for (at, keys) in strokes(prompt, tap.index).iter().enumerate() {
            if at > 0 {
                thread::sleep(BETWEEN_STEPS);
            }
            self.agents.press(running, keys)?;
        }
        channel.answer_press(tap.press, None);
        let chose = if prompt.approval {
            label.clone()
        } else {
            format!("Selected: {label}")
        };
        let status = format!("✓ {chose} by {}", tap.name);
        self.close_prompt(folder, app, account, target, offered, &status, channel);
        Ok(())
    }
}
