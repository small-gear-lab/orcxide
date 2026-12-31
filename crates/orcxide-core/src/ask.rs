// The questions of an agent and the keys that answer them in its terminal are ported from Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/native-chat/input/native-chat-ask.ts
//   src/shared/native-chat/input/questions/native-chat-ask-option-preview.ts
//   src/shared/native-chat/input/questions/native-chat-ask-answer.ts
// The questions of Codex that do not wait follow commit 520eb2c0f4:
//   src/shared/native-chat/input/questions/codex-async-question-input.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A question an agent asks with choices: Claude Code with `AskUserQuestion`, Codex with `request_user_input`.

use std::path::Path;

use serde_json::Value;

/// One question and what can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub text: String,
    pub header: String,
    /// Several choices can be made.
    pub several: bool,
    /// The label and the description of each choice.
    pub choices: Vec<(String, String)>,
    /// Claude Code shows the choices beside a preview of each, which takes other keys.
    previews: bool,
}

/// What the user chose for one question: choices by their place, and words of their own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    pub chosen: Vec<usize>,
    pub other: String,
}

/// What is written to the terminal in one go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stroke {
    Keys(Vec<u8>),
    /// Words of the user, to be written as input and not as keys.
    Text(String),
}

fn string<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn flag(value: &Value, name: &str) -> bool {
    value.get(name).and_then(Value::as_bool) == Some(true)
}

/// The questions in what the tool was given; none when it asks nothing that can be read.
#[must_use]
pub fn questions_of(input: &Value) -> Vec<Question> {
    let listed = input.get("questions").and_then(Value::as_array);
    listed
        .into_iter()
        .flatten()
        .filter_map(|raw| {
            let several = ["multiSelect", "multiple", "multi"]
                .iter()
                .any(|name| flag(raw, name));
            let options = raw.get("options").and_then(Value::as_array);
            let options = options.map_or_default(Vec::as_slice);
            let choices: Vec<(String, String)> = options
                .iter()
                .filter_map(|option| {
                    let label = option.as_str().or_else(|| option.get("label")?.as_str())?;
                    Some((label.to_owned(), string(option, "description").to_owned()))
                })
                .collect();
            let text = string(raw, "question").to_owned();
            let previews = !several
                && options
                    .iter()
                    .any(|option| !string(option, "preview").trim().is_empty());
            (!text.is_empty() || !choices.is_empty()).then(|| Question {
                text,
                header: string(raw, "header").to_owned(),
                several,
                choices,
                previews,
            })
        })
        .collect()
}

/// The tool of Codex that asks and goes on with its work; the answer is a later message of the user.
pub const ASYNC_QUESTION_TOOL: &str = "request_user_input_async";

/// The questions of a call of [`ASYNC_QUESTION_TOOL`], whose questions have a title and choices of words.
pub fn async_questions_of(input: &Value) -> Vec<Question> {
    let listed = input.get("questions").and_then(Value::as_array);
    listed
        .into_iter()
        .flatten()
        .filter_map(|raw| {
            let text = raw.get("title")?.as_str()?.to_owned();
            let options = raw.get("options").and_then(Value::as_array);
            let choices = options
                .into_iter()
                .flatten()
                .filter_map(|label| Some((label.as_str()?.to_owned(), String::new())))
                .collect();
            Some(Question {
                text,
                header: String::new(),
                several: false,
                choices,
                previews: false,
            })
        })
        .collect()
}

/// The message that answers `questions` which did not wait: each answered one quoted, then the answer.
#[must_use]
pub fn answer_message(questions: &[Question], answers: &[Answer]) -> String {
    let answered = questions
        .iter()
        .zip(answers)
        .filter_map(|(question, answer)| {
            let chosen = answer.chosen.iter();
            let mut labels: Vec<&str> = chosen
                .filter_map(|&at| question.choices.get(at).map(|(label, _)| label.as_str()))
                .collect();
            let other = answer.other.trim();
            if !other.is_empty() {
                labels.push(other);
            }
            (!labels.is_empty())
                .then(|| format!("{}{}", quote_of(&question.text), labels.join(", ")))
        });
    answered.collect::<Vec<_>>().join("\n\n")
}

/// The quote that opens the answer to the question `text`.
#[must_use]
pub fn quote_of(text: &str) -> String {
    format!("> {}\n\n", text.replace(['\r', '\n'], " "))
}

/// The questions that a Codex session waits on: the last call of `request_user_input` that has no output.
#[must_use]
pub fn codex_questions(rollout: &str) -> Vec<Question> {
    let mut asked: Option<(String, Vec<Question>)> = None;
    for line in rollout.lines() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(payload) = line.get("payload") else {
            continue;
        };
        let call = string(payload, "call_id");
        match string(payload, "type") {
            "function_call" if string(payload, "name") == "request_user_input" => {
                let input = serde_json::from_str(string(payload, "arguments")).unwrap_or_default();
                asked = Some((call.to_owned(), questions_of(&input)));
            }
            "function_call_output" if asked.as_ref().is_some_and(|(id, _)| id == call) => {
                asked = None;
            }
            _ => {}
        }
    }
    asked.map_or_default(|(_, questions)| questions)
}

/// [`codex_questions`] of the end of a session file.
#[must_use]
pub fn codex_questions_in(file: &Path) -> Vec<Question> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let end = || -> std::io::Result<Vec<u8>> {
        let mut rollout = std::fs::File::open(file)?;
        let length = rollout.metadata()?.len();
        rollout.seek(SeekFrom::Start(length.saturating_sub(256 * 1024)))?;
        let mut bytes = Vec::new();
        rollout.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    end().map_or_default(|bytes| codex_questions(&String::from_utf8_lossy(&bytes)))
}

impl Answer {
    fn is_given(&self) -> bool {
        !self.chosen.is_empty() || !self.other.trim().is_empty()
    }
}

/// Whether anything was answered, so that there is something to send.
#[must_use]
pub fn is_answered(answers: &[Answer]) -> bool {
    answers.iter().any(Answer::is_given)
}

const ENTER: &[u8] = b"\r";
const NEXT_TAB: &[u8] = b"\x1b[C";
const PREVIOUS_ROW: &[u8] = b"\x1b[A";
const NEXT_ROW: &[u8] = b"\x1b[B";

fn key(bytes: &[u8]) -> Stroke {
    Stroke::Keys(bytes.to_vec())
}

/// The key of the choice at `place`, counted from 0: the selectors number their rows from 1.
fn number(place: usize) -> Stroke {
    Stroke::Keys((place + 1).to_string().into_bytes())
}

/// The keys that give these answers to the selector of Claude Code. Each is written by itself, with time for the
/// selector to draw between them.
#[must_use]
pub fn claude_strokes(questions: &[Question], answers: &[Answer]) -> Vec<Stroke> {
    let many = questions.len() > 1;
    let mut strokes = Vec::new();
    for (at, question) in questions.iter().enumerate() {
        let answer = answers.get(at).cloned().unwrap_or_default();
        let other = answer.other.trim().to_owned();
        // The row after the choices takes words of the user.
        let own = number(question.choices.len());
        if question.previews && answer.is_given() {
            let first = answer.chosen.first().copied();
            if first == Some(0) && !other.is_empty() && question.choices.len() > 1 {
                // A note holds only once the focus has moved, and the first row starts focused.
                strokes.extend([number(1), number(0)]);
            } else if let Some(first) = first {
                strokes.push(number(first));
            }
            if !other.is_empty() {
                strokes.extend([key(b"n"), Stroke::Text(other)]);
            }
            strokes.push(key(ENTER));
        } else if question.several {
            strokes.extend(answer.chosen.iter().map(|&place| number(place)));
            if !other.is_empty() {
                strokes.extend([own, Stroke::Text(other), key(ENTER)]);
            }
            // Nothing moves on by itself where several can be chosen.
            strokes.push(key(NEXT_TAB));
        } else if !other.is_empty() {
            let chosen = answer.chosen.iter();
            let mut said: Vec<&str> = chosen
                .filter_map(|&place| Some(question.choices.get(place)?.0.as_str()))
                .collect();
            said.push(&other);
            strokes.extend([own, Stroke::Text(said.join(", ")), key(ENTER)]);
        } else if let Some(&first) = answer.chosen.first() {
            strokes.push(number(first));
        } else if many {
            strokes.push(key(NEXT_TAB));
        }
    }
    let submits = many || questions.first().is_some_and(|q| q.several);
    if submits && !strokes.is_empty() {
        strokes.push(key(ENTER));
    }
    strokes
}

/// The same for Codex, which takes an answer with the last digit and writes notes on the focused row.
#[must_use]
pub fn codex_strokes(questions: &[Question], answers: &[Answer]) -> Vec<Stroke> {
    let mut skipped = false;
    let mut strokes = Vec::new();
    for (at, question) in questions.iter().enumerate() {
        let answer = answers.get(at).cloned().unwrap_or_default();
        let chosen = answer.chosen.first().copied();
        let note = answer.other.trim().to_owned();
        if !note.is_empty() {
            let target = chosen.unwrap_or(question.choices.len());
            let back = (question.choices.len() + 1).saturating_sub(target);
            let (row, steps) = if back < target {
                (PREVIOUS_ROW, back)
            } else {
                (NEXT_ROW, target)
            };
            strokes.extend(std::iter::repeat_n(key(row), steps));
            strokes.extend([key(b"\t"), Stroke::Text(note), key(ENTER)]);
        } else if let Some(chosen) = chosen {
            strokes.push(number(chosen));
        } else {
            skipped = true;
            strokes.push(key(b"\x7f"));
            let last = at + 1 == questions.len();
            strokes.push(key(if last { ENTER } else { NEXT_TAB }));
        }
    }
    // It asks to confirm when questions were left out.
    if skipped {
        strokes.push(key(ENTER));
    }
    strokes
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_question_that_does_not_wait_is_read_and_answered_by_a_quote() {
        let input = serde_json::json!({"questions": [
            {"title": "Which\nway?", "options": ["left", "right"]},
            {"title": "Why?"},
        ]});
        let questions = super::async_questions_of(&input);
        assert_eq!(questions.len(), 2);
        let answers = [
            super::Answer {
                chosen: vec![1],
                other: String::new(),
            },
            super::Answer::default(),
        ];
        assert_eq!(
            super::answer_message(&questions, &answers),
            "> Which way?\n\nright"
        );
    }

    use super::*;

    fn asked(several: bool, preview: &str) -> Vec<Question> {
        questions_of(&serde_json::json!({ "questions": [{
            "question": "Which?",
            "header": "Color",
            "multiSelect": several,
            "options": [
                { "label": "Red", "description": "warm", "preview": preview },
                { "label": "Blue" },
            ],
        }]}))
    }

    fn answer(chosen: &[usize], other: &str) -> Answer {
        Answer {
            chosen: chosen.to_vec(),
            other: other.to_owned(),
        }
    }

    fn written(strokes: &[Stroke]) -> Vec<String> {
        strokes
            .iter()
            .map(|stroke| match stroke {
                Stroke::Keys(keys) => String::from_utf8_lossy(keys).into_owned(),
                Stroke::Text(text) => format!("<{text}>"),
            })
            .collect()
    }

    #[test]
    fn a_question_is_read_with_its_choices() {
        let questions = asked(false, "");
        assert_eq!(questions[0].header, "Color");
        assert_eq!(questions[0].choices[0], ("Red".into(), "warm".into()));
        assert!(!questions[0].several);
        assert_eq!(questions_of(&serde_json::json!({ "command": "ls" })), []);
    }

    #[test]
    fn claude_is_answered_with_the_numbers_of_its_rows() {
        let one = asked(false, "");
        let strokes = |answers: &[Answer]| written(&claude_strokes(&one, answers));
        assert_eq!(strokes(&[answer(&[1], "")]), ["2"]);
        assert_eq!(strokes(&[answer(&[], "green")]), ["3", "<green>", "\r"]);
        assert_eq!(
            written(&claude_strokes(&asked(true, ""), &[answer(&[0, 1], "")])),
            ["1", "2", "\x1b[C", "\r"]
        );
        assert_eq!(
            written(&claude_strokes(&asked(false, "x"), &[answer(&[0], "why")])),
            ["2", "1", "n", "<why>", "\r"]
        );
        let two = [one.clone(), one].concat();
        assert_eq!(
            written(&claude_strokes(
                &two,
                &[answer(&[0], ""), Answer::default()]
            )),
            ["1", "\x1b[C", "\r"]
        );
    }

    #[test]
    fn codex_is_answered_and_asked_again_about_what_was_left_out() {
        let one = asked(false, "");
        assert_eq!(written(&codex_strokes(&one, &[answer(&[1], "")])), ["2"]);
        assert_eq!(
            written(&codex_strokes(&one, &[answer(&[], "green")])),
            ["\x1b[A", "\t", "<green>", "\r"]
        );
        assert_eq!(
            written(&codex_strokes(&one, &[Answer::default()])),
            ["\x7f", "\r", "\r"]
        );
    }

    #[test]
    fn a_codex_question_waits_until_it_has_an_output() {
        let call = r#"{"type":"response_item","payload":{"type":"function_call","name":"request_user_input","call_id":"c1","arguments":"{\"questions\":[{\"question\":\"Go?\",\"options\":[\"yes\"]}]}"}}"#;
        let output = r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"yes"}}"#;
        assert_eq!(codex_questions(call)[0].text, "Go?");
        assert_eq!(codex_questions(&format!("{call}\n{output}")), []);
    }
}
