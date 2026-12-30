// Which messages of a settled turn are folded behind its answer follows Orca (https://github.com/stablyai/orca),
// commit ff0a65441080:
//   src/shared/native-chat/transcript/folding/native-chat-turn-fold.ts
//   src/renderer/src/components/native-chat/conversation/slots/native-chat-transcript-slots.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The details of a turn that is over: what was thought, run and said on the way to the answer, which is folded until
//! the line that says how long the turn took is pressed.

use std::collections::{HashMap, HashSet};

use orcxide_core::{Aside, Message};

use super::{Chat, progress, started};
use crate::status::Status;

/// What of the chat is folded.
#[derive(Debug, Default)]
pub(super) struct Folds {
    /// The messages that are not shown.
    pub hidden: HashSet<usize>,
    /// The turns that have details, by the message that asked, and whether they are shown.
    pub turns: HashMap<usize, bool>,
    /// The updates of a bot's chat, which stand as one row where they follow each other.
    pub updates: HashSet<usize>,
    /// The turns that are not shown, by the message that asked: they have no line of their time.
    pub no_bar: HashSet<usize>,
    /// The replies that are shown as "Nothing to report".
    pub nothing: HashSet<usize>,
}

impl Chat {
    /// Whether the last turn still goes on: one that waits for an answer is not over either.
    pub(super) fn live(&self) -> bool {
        let status = Status::read(&self.status_file);
        matches!(status, Some(Status::Working | Status::Waiting))
    }

    /// The turns of this chat that are over, folded unless they were opened.
    pub(super) fn folds(&self) -> Folds {
        let live = self.live();
        let mut folds = folds(&self.messages, live, &self.opened);
        super::bot_rows::quiet(&mut folds, &self.messages, live, self.bot.as_ref());
        folds
    }
}

#[cfg(test)]
impl crate::workbench::Workbench {
    /// How many messages of the chat are folded away.
    pub(in crate::workbench) fn chat_folded(&self) -> usize {
        self.chat
            .as_ref()
            .map_or(0, |chat| chat.folds().hidden.len())
    }
}

/// By what the turn that was asked for at `at` is remembered as open; the place of a message changes when earlier
/// ones are loaded.
pub(super) fn key(message: &Message) -> Option<String> {
    message.at.map(|at| format!("turn:{at}"))
}

/// A card that outlives its turn, and may be all that tells how it ended.
fn outlives(message: &Message) -> bool {
    let call = message.call.as_deref();
    call.is_some_and(|call| call.subagent.is_some() || started::given(call).is_some())
}

/// What tells of the turn itself stands whatever the answer is.
const fn explains(message: &Message) -> bool {
    matches!(
        message.aside,
        Some(
            Aside::Compaction
                | Aside::ContextCleared
                | Aside::Interrupted
                | Aside::Warning
                | Aside::Hook
        )
    )
}

/// Words that the agent said to the user.
const fn says(message: &Message) -> bool {
    !message.tool && message.aside.is_none() && !message.text.is_empty()
}

fn asks(message: &Message) -> bool {
    let call = message.call.as_deref();
    call.is_some_and(|call| call.name == "AskUserQuestion")
}

/// The answers among the messages of one turn: the last words or error, words that other words follow without work
/// between them, and those that lead into a question.
fn answers(turn: &[Message]) -> HashSet<usize> {
    let mut answers = HashSet::new();
    let (mut latest, mut previous, mut thought) = (None, None::<usize>, None);
    // A reply that thinking split: the later piece and the earlier one show or fold together.
    let mut split = HashMap::new();
    for (at, message) in turn.iter().enumerate() {
        let before = previous;
        if message.aside == Some(Aside::Reasoning) {
            thought = Some(at);
        } else if !outlives(message) {
            if let Some(before) = before.filter(|&before| says(&turn[before]) && says(message)) {
                if thought.is_some_and(|thought| thought > before) {
                    split.insert(at, before);
                } else {
                    answers.insert(before);
                }
            }
            previous = Some(at);
        }
        // The quiet marker is not an answer that would fold the report before it away.
        let marker = orcxide_core::is_quiet_bot_reply(&message.text);
        if (says(message) && !marker) || message.aside == Some(Aside::Error) {
            latest = Some(at);
        }
        if asks(message) && latest.is_some() && latest == before {
            answers.extend(latest);
        }
    }
    answers.extend(latest);
    let pieces: Vec<usize> = answers.iter().copied().collect();
    for mut piece in pieces {
        while let Some(&earlier) = split.get(&piece) {
            answers.insert(earlier);
            piece = earlier;
        }
    }
    answers
}

/// Fold the turns that are over, but those that `open` names.
pub(super) fn folds(messages: &[Message], working: bool, open: &HashSet<String>) -> Folds {
    let mut folds = Folds::default();
    // What a card of a setup told a bot is not shown, so no line could open its turn.
    let asked = |message: &Message| message.from_user;
    let mut start = messages.iter().position(asked);
    while let Some(at) = start {
        let next = messages[at + 1..].iter().position(asked);
        let next = next.map(|next| at + 1 + next);
        let turn = &messages[at + 1..next.unwrap_or(messages.len())];
        start = next;
        if crate::google::setup::cards::told_by_a_card(&messages[at].text) {
            continue;
        }
        // A turn whose times are not known has no line to open it with.
        let running = working && next.is_none();
        if running || progress::turn_line(messages, at, false, 0).is_none() {
            continue;
        }
        let answers = answers(turn);
        let details: Vec<usize> = (0..turn.len())
            .filter(|place| {
                let message = &turn[*place];
                !answers.contains(place) && !outlives(message) && !explains(message)
            })
            .collect();
        if details.is_empty() {
            continue;
        }
        let shown = key(&messages[at]).is_some_and(|key| open.contains(&key));
        folds.turns.insert(at, shown);
        if !shown {
            folds
                .hidden
                .extend(details.iter().map(|place| at + 1 + place));
        }
    }
    folds
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use orcxide_core::{Aside, Message, ToolCall};

    use super::folds;

    fn said(text: &str, aside: Option<Aside>) -> Message {
        Message {
            from_user: false,
            text: text.to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: Some(5),
            aside,
            record: None,
        }
    }

    fn asked(at: i64) -> Message {
        Message {
            from_user: true,
            at: Some(at),
            ..said("do it", None)
        }
    }

    fn ran(name: &str) -> Message {
        let input = serde_json::json!({"command": "ls"});
        Message {
            tool: true,
            call: Some(Box::new(ToolCall::new("1", name, &input))),
            ..said("", None)
        }
    }

    #[test]
    fn a_turn_that_is_over_keeps_its_answer_and_what_tells_of_it() {
        let messages = [
            asked(1),                                   // 0
            said("Weigh it", Some(Aside::Reasoning)),   // 1
            said("Let me look", None),                  // 2
            ran("Bash"),                                // 3
            said("Found it", None),                     // 4
            said("And fixed it", None),                 // 5
            said("Compacted", Some(Aside::Compaction)), // 6
            asked(10),                                  // 7
            said("Just this", None),                    // 8
            asked(20),                                  // 9
            said("Which one, then", None),              // 10
            ran("AskUserQuestion"),                     // 11
            said("Done", None),                         // 12
        ];
        let none = HashSet::new();
        let folded = folds(&messages, false, &none);
        assert_eq!(folded.hidden, HashSet::from([1, 2, 3, 11]));
        assert_eq!(folded.turns.len(), 2);
        // The turn that runs stays open.
        assert_eq!(
            folds(&messages, true, &none).hidden,
            HashSet::from([1, 2, 3])
        );
        let open = HashSet::from(["turn:1".to_owned()]);
        let folded = folds(&messages, false, &open);
        assert_eq!(folded.hidden, HashSet::from([11]));
        assert_eq!(folded.turns.get(&0), Some(&true));
    }
}
