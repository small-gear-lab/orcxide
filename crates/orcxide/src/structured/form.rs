// What a form of an MCP server becomes on the card of a question, and the answer that goes back, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/main/claude/structured/permissions/claude-mcp-elicitation.ts
//   src/main/codex/structured/prompts/codex-mcp-form-elicitation.ts
//   src/main/acp/requests/acp-form-elicitation.ts
//   src/main/acp/requests/acp-form-field-choices.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The input that an MCP server asks for: a form is shown as the questions of the chat, one for each field, and one
//! without fields, or a page to open, as something to allow or refuse.

use serde_json::{Map, Value, json};

use super::session::{Answered, Ask, Reply};
use crate::i18n::{tr, trf};

/// The most fields that the card shows. A server reads the answer as data, so a form with more is not shown.
const FIELDS: usize = 4;

/// The tool name of the approval that opens a page.
pub const PAGE: &str = "elicitation_url";

/// What is asked of the user for the elicitation `request` of the server `server`; none for one that can not be
/// shown in full, which is declined. The names of the fields are those of Claude Code and of Codex.
pub fn ask(server: &str, request: &Value) -> Option<Ask> {
    let message = request["message"].as_str().unwrap_or_default().trim();
    let approval = |tool: &str, input| {
        Some(Ask::Approval {
            tool: tool.to_owned(),
            input,
            always: false,
        })
    };
    match request["mode"].as_str() {
        Some("url") => {
            let url = request["url"]
                .as_str()
                .filter(|url| super::mcp::web_url(url))?;
            return approval(PAGE, json!({"url": url, "description": message}));
        }
        None | Some("form") => {}
        Some(_) => return None,
    }
    let schema = request
        .get("requestedSchema")
        .or_else(|| request.get("requested_schema"))
        .filter(|schema| !schema.is_null());
    let properties = match schema {
        None => None,
        Some(schema) if schema["type"].as_str().is_none_or(|kind| kind == "object") => {
            schema["properties"].as_object()
        }
        Some(_) => return None,
    };
    let required: Vec<&str> = schema
        .and_then(|schema| schema["required"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let Some(properties) = properties.filter(|p| !p.is_empty()) else {
        return required
            .is_empty()
            .then(|| approval(server, json!({"description": message})))?;
    };
    if properties.len() > FIELDS || required.iter().any(|name| !properties.contains_key(*name)) {
        return None;
    }
    let mut questions = Vec::new();
    let mut fields = Vec::new();
    for (name, property) in properties {
        let choices = choices(property)?;
        let own: Vec<&str> = ["title", "description"]
            .iter()
            .filter_map(|key| property[*key].as_str())
            .filter(|text| !text.is_empty())
            .collect();
        // The message of the form opens the first card.
        let mut words: Vec<&str> = Vec::new();
        if !message.is_empty() && (questions.is_empty() || own.is_empty()) {
            words.push(message);
        }
        words.extend(own.iter().filter(|text| **text != message));
        if words.is_empty() {
            words.push(name);
        }
        let options: Vec<Value> = choices
            .iter()
            .map(|(label, _)| json!({"label": label}))
            .collect();
        questions.push(json!({
            "header": property["title"].as_str().unwrap_or(name),
            "question": words.join("\n\n"),
            "multiSelect": property["type"] == "array",
            "options": options,
        }));
        fields.push(json!({
            "name": name,
            "type": property["type"],
            "required": required.contains(&name.as_str()),
            "values": choices.into_iter().map(|(_, value)| value).collect::<Vec<_>>(),
        }));
    }
    Some(Ask::Question {
        input: json!({"questions": questions, "fields": fields}),
    })
}

/// The labels and values that a field offers, none for one that is typed; none at all for a field that the card can
/// not show.
fn choices(property: &Value) -> Option<Vec<(String, String)>> {
    let kind = property["type"].as_str()?;
    let listed = |of: &Value, titled: &str| -> Option<Vec<(String, String)>> {
        if let Some(choices) = of[titled].as_array() {
            return choices
                .iter()
                .map(|choice| {
                    let value = choice["const"].as_str()?;
                    let label = choice["title"].as_str().filter(|t| !t.is_empty());
                    Some((label.unwrap_or(value).to_owned(), value.to_owned()))
                })
                .collect();
        }
        of["enum"].as_array().map_or_else(
            || Some(Vec::new()),
            |values| {
                let names = of["enumNames"].as_array();
                values
                    .iter()
                    .enumerate()
                    .map(|(at, value)| {
                        let value = value.as_str()?;
                        let name = names.and_then(|names| names.get(at)?.as_str());
                        Some((name.unwrap_or(value).to_owned(), value.to_owned()))
                    })
                    .collect()
            },
        )
    };
    match kind {
        "boolean" => Some(vec![
            (tr("Yes").to_owned(), "true".to_owned()),
            (tr("No").to_owned(), "false".to_owned()),
        ]),
        "string" => listed(property, "oneOf"),
        "number" | "integer" => Some(Vec::new()),
        "array" => listed(&property["items"], "anyOf").filter(|choices| !choices.is_empty()),
        _ => None,
    }
}

/// The content of the form as it was answered, or what is wrong with the answers.
fn content(input: &Value, answers: &[Answered]) -> Result<Map<String, Value>, String> {
    let mut content = Map::new();
    let fields = input["fields"].as_array().into_iter().flatten();
    for (at, field) in fields.enumerate() {
        let name = field["name"].as_str().unwrap_or_default();
        let answer = answers.get(at).cloned().unwrap_or_default();
        let typed = answer.other.trim();
        let values: Vec<&str> = answer
            .chosen
            .iter()
            .filter_map(|&at| field["values"].get(at)?.as_str())
            .collect();
        let offers = field["values"].as_array().is_some_and(|v| !v.is_empty());
        let value = match field["type"].as_str() {
            Some("array") => (!values.is_empty()).then(|| json!(values)),
            Some("boolean") => values.first().map(|&value| json!(value == "true")),
            Some(kind @ ("number" | "integer")) if !typed.is_empty() => {
                let number = if kind == "integer" {
                    typed.parse::<i64>().ok().map(Value::from)
                } else {
                    typed
                        .parse::<f64>()
                        .ok()
                        .filter(|number| number.is_finite())
                        .map(Value::from)
                };
                Some(number.ok_or_else(|| trf("{} needs a number.", &[name]))?)
            }
            _ if offers => values.first().map(|&value| json!(value)),
            _ => (!typed.is_empty()).then(|| json!(typed)),
        };
        match value {
            Some(value) => {
                content.insert(name.to_owned(), value);
            }
            None if field["required"] == true => {
                return Err(trf("{} needs an answer.", &[name]));
            }
            None => {}
        }
    }
    Ok(content)
}

/// The action and content that answer `ask`; what is wrong, when the answers do not make up the form.
pub fn answer(ask: &Ask, reply: &Reply) -> Result<(&'static str, Value), String> {
    match (ask, reply) {
        (Ask::Question { input }, Reply::Answers(answers)) => {
            content(input, answers).map(|content| ("accept", Value::Object(content)))
        }
        (Ask::Approval { .. }, Reply::Allow | Reply::Always) => Ok(("accept", json!({}))),
        (Ask::Approval { .. }, _) => Ok(("decline", Value::Null)),
        (Ask::Question { .. }, _) => Ok(("cancel", Value::Null)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Value {
        json!({"message": "Who?", "requestedSchema": {"type": "object", "required": ["name"], "properties": {
            "age": {"type": "integer"},
            "name": {"type": "string", "title": "Name"},
            "sure": {"type": "boolean"},
        }}})
    }

    fn typed(other: &str, chosen: &[usize]) -> Answered {
        Answered {
            chosen: chosen.to_vec(),
            other: other.to_owned(),
        }
    }

    #[test]
    fn a_form_is_asked_field_by_field_and_answered_with_its_types() {
        let asked = ask("files", &form()).expect("shown");
        let Ask::Question { input } = &asked else {
            panic!("no question");
        };
        assert_eq!(orcxide_core::questions_of(input).len(), 3);
        // The fields come in the order of the form.
        let answers = vec![typed("7", &[]), typed("Ann", &[]), typed("", &[0])];
        let (action, content) = answer(&asked, &Reply::Answers(answers)).expect("answered");
        assert_eq!(action, "accept");
        assert_eq!(content, json!({"age": 7, "name": "Ann", "sure": true}));
        let missing = vec![typed("x", &[])];
        assert!(answer(&asked, &Reply::Answers(missing)).is_err());
        let nameless = vec![typed("", &[]), typed("", &[])];
        assert!(answer(&asked, &Reply::Answers(nameless)).is_err());
    }

    #[test]
    fn what_has_no_fields_is_allowed_and_what_can_not_be_shown_is_not_asked() {
        let confirm = ask("files", &json!({"message": "Go on?"})).expect("shown");
        assert!(matches!(confirm, Ask::Approval { .. }));
        let page = ask("files", &json!({"mode": "url", "url": "https://x.example"}));
        assert!(matches!(page, Some(Ask::Approval { tool, .. }) if tool == PAGE));
        assert_eq!(ask("f", &json!({"mode": "url", "url": "file:///a"})), None);
        let nested = json!({"requestedSchema": {"properties": {"a": {"type": "object"}}}});
        assert_eq!(ask("files", &nested), None);
    }
}
