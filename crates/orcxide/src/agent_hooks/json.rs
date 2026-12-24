// Which entries are orcxide's own, and how they are put into the hooks of an agent and taken out again, follows Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/agent-hooks/installation/commands/managed-hook-command-matching.ts
//   src/main/agent-hooks/installation/commands/posix-hook-command.ts
//   src/main/agent-hooks/installation/configuration/hooks-json-read.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The hooks in a JSON object of an agent: only what orcxide put there is ever changed or removed.

use serde_json::{Map, Value};

/// The name of the script that every installed command runs, in the directory of orcxide.
pub const SCRIPT: &str = "agent-hooks/orcxide-hook.sh";

/// Whether a command is one that orcxide wrote. A command of the user that only mentions the script is not.
pub fn is_ours(command: &str) -> bool {
    command.starts_with("if [ -f '")
        && command.contains(&format!("/{SCRIPT}' ]; then /bin/sh "))
        && command.ends_with("; fi")
}

fn runs_ours(value: Option<&Value>) -> bool {
    value.and_then(Value::as_str).is_some_and(is_ours)
}

/// Whether this hook, or definition of hooks, has a command of ours in its own fields.
fn is_our_hook(hook: &Value) -> bool {
    // Arguments of the user make it another command.
    if hook
        .get("args")
        .is_some_and(|args| args.as_array().is_none_or(|a| !a.is_empty()))
    {
        return false;
    }
    runs_ours(hook.get("command"))
        || runs_ours(hook.get("bash"))
        || runs_ours(hook.get("action").and_then(|action| action.get("command")))
}

/// A definition without what is ours; nothing when nothing else was in it. What is not understood is kept.
pub fn without_ours(definition: &Value) -> Option<Value> {
    if is_our_hook(definition) {
        return None;
    }
    let Some(hooks) = definition.get("hooks").and_then(Value::as_array) else {
        return Some(definition.clone());
    };
    if !hooks.iter().any(is_our_hook) {
        return Some(definition.clone());
    }
    let others: Vec<Value> = hooks.iter().filter(|h| !is_our_hook(h)).cloned().collect();
    if others.is_empty() {
        return None;
    }
    let mut definition = definition.clone();
    definition["hooks"] = others.into();
    Some(definition)
}

/// Make the events of `map` hold exactly `wanted` of ours, beside what the user has there.
///
/// An event that is not a list is left as it is, and nothing is changed then.
pub fn merge(map: &mut Map<String, Value>, wanted: &[(String, Value)]) -> Result<(), String> {
    for (event, _) in wanted {
        if map.get(event).is_some_and(|value| !value.is_array()) {
            return Err(format!("{event} is not a list"));
        }
    }
    let events: Vec<String> = map.keys().cloned().collect();
    for event in events {
        let Some(definitions) = map.get(&event).and_then(Value::as_array) else {
            continue;
        };
        let new = wanted.iter().find(|(name, _)| *name == event);
        // Already as it should be: nothing moves.
        if let Some((_, new)) = new
            && definitions.iter().filter(|d| *d == new).count() == 1
            && definitions
                .iter()
                .all(|d| d == new || without_ours(d).as_ref() == Some(d))
        {
            continue;
        }
        let kept: Vec<Value> = definitions.iter().filter_map(without_ours).collect();
        if kept == *definitions {
            continue;
        }
        if kept.is_empty() {
            map.shift_remove(&event);
        } else {
            map.insert(event, kept.into());
        }
    }
    for (event, new) in wanted {
        let list = map
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(list) = list.as_array_mut()
            && !list.contains(new)
        {
            list.push(new.clone());
        }
    }
    Ok(())
}

/// [`merge`] into the object under `key` of `root`, which is made when there is something to put there, and goes
/// when taking ours out leaves it empty.
pub fn merge_under(
    root: &mut Map<String, Value>,
    key: &str,
    wanted: &[(String, Value)],
) -> Result<(), String> {
    let mut map = match root.get(key) {
        Some(Value::Object(map)) => map.clone(),
        None => Map::new(),
        Some(_) => return Err(format!("{key} is not an object")),
    };
    let before = map.clone();
    merge(&mut map, wanted)?;
    if map == before {
        return Ok(());
    }
    if map.is_empty() {
        root.shift_remove(key);
    } else {
        root.insert(key.to_owned(), map.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const OURS: &str = "if [ -f '/c/agent-hooks/orcxide-hook.sh' ]; then /bin/sh '/c/agent-hooks/orcxide-hook.sh' a b; else :; fi";

    fn ours() -> Value {
        json!({"hooks": [{"type": "command", "command": OURS}]})
    }

    #[test]
    fn only_a_command_that_orcxide_wrote_is_taken_for_its_own() {
        assert!(is_ours(OURS));
        assert!(!is_ours(&format!("mine; {OURS}")));
        assert!(!is_ours(&format!("{OURS} && mine")));
        assert!(!is_ours("/bin/sh /c/agent-hooks/orcxide-hook.sh"));
    }

    #[test]
    fn the_hooks_of_the_user_stay_where_they_are() {
        let mine = json!({"matcher": "*", "hooks": [{"type": "command", "command": "mine"}]});
        let mut map = json!({"Stop": [mine], "Other": [mine]})
            .as_object()
            .expect("object")
            .clone();
        let wanted = [("Stop".to_owned(), ours())];
        merge(&mut map, &wanted).expect("merged");
        assert_eq!(
            Value::from(map.clone()),
            json!({"Stop": [mine, ours()], "Other": [mine]})
        );
        // Again, also when the user added one after ours, and nothing moves.
        map.get_mut("Stop")
            .and_then(Value::as_array_mut)
            .expect("list")
            .push(json!({"command": "later"}));
        let before = map.clone();
        merge(&mut map, &wanted).expect("merged");
        assert_eq!(map, before);
        merge(&mut map, &[]).expect("removed");
        assert_eq!(
            Value::from(map),
            json!({"Stop": [mine, {"command": "later"}], "Other": [mine]})
        );
    }

    #[test]
    fn ours_is_taken_out_of_a_definition_that_the_user_shares() {
        let shared = json!({"matcher": "*", "hooks": [{"command": "mine"}, {"command": OURS}]});
        assert_eq!(
            without_ours(&shared),
            Some(json!({"matcher": "*", "hooks": [{"command": "mine"}]}))
        );
        assert_eq!(without_ours(&ours()), None);
        assert_eq!(without_ours(&json!("odd")), Some(json!("odd")));
    }

    #[test]
    fn what_is_not_a_list_or_an_object_is_refused() {
        let mut root = json!({"hooks": {"Stop": "mine"}})
            .as_object()
            .expect("object")
            .clone();
        let wanted = [("Stop".to_owned(), ours())];
        assert!(merge_under(&mut root, "hooks", &wanted).is_err());
        let mut root = json!({"hooks": []}).as_object().expect("object").clone();
        assert!(merge_under(&mut root, "hooks", &wanted).is_err());
    }
}
