// The models of each agent and how one is asked for are ported from Orca (https://github.com/stablyai/orca),
// commit 5958ef38f8c1, under src/shared/agent-session/options/catalog-providers/:
//   agent-session-option-catalog-claude-codex.ts
//   agent-session-option-catalog-gemini-cursor.ts
//   agent-session-option-catalog-grok.ts
//   agent-session-option-catalog-codebuddy.ts
// The effort levels and how one is asked for are from the same files at commit 9e2ada721b08.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The models an agent can be started with.

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
}

macro_rules! models {
    ($(($id:literal, $name:literal)),+) => {
        &[$(Model { id: $id, name: $name }),+]
    };
}

/// The models to choose from for the agent of this id; none for one whose models are not known beforehand.
#[must_use]
pub fn models(agent: &str) -> &'static [Model] {
    match agent {
        "claude" => models![
            ("fable", "Fable"),
            ("opus", "Opus"),
            ("sonnet", "Sonnet"),
            ("haiku", "Haiku")
        ],
        "codex" => models![
            ("gpt-5.6-sol", "GPT-5.6 Sol"),
            ("gpt-5.6-terra", "GPT-5.6 Terra"),
            ("gpt-5.6-luna", "GPT-5.6 Luna"),
            ("gpt-5.5", "GPT-5.5"),
            ("gpt-5.2-codex", "GPT-5.2 Codex")
        ],
        "gemini" => models![
            ("gemini-3.1-pro-preview", "Gemini 3.1 Pro Preview"),
            ("gemini-3.8-flash", "Gemini 3.8 Flash"),
            ("gemini-3-flash-preview", "Gemini 3 Flash Preview"),
            ("gemini-2.5-pro", "Gemini 2.5 Pro"),
            ("gemini-3.5-flash-lite", "Gemini 3.5 Flash Lite")
        ],
        "cursor" => models![
            ("auto", "Auto"),
            ("gpt-5.3-codex", "GPT-5.3 Codex"),
            ("claude-opus-4-8", "Claude Opus 4.8")
        ],
        "grok" => models![
            ("grok-4.7", "Grok 4.7"),
            ("grok-4.6", "Grok 4.6"),
            ("grok-4.5", "Grok 4.5")
        ],
        "codebuddy" => models![
            ("default-model", "Default"),
            ("fast-model", "Fast"),
            ("balanced-model", "Balanced"),
            ("primary-model", "Primary"),
            ("deep-model", "Deep")
        ],
        _ => &[],
    }
}

const EFFORTS: [&str; 8] = [
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "max",
    "ultra",
    "persistent",
];

/// The levels of effort a model of this agent can be started with; none where the agent takes none. A model that
/// is not in [`models`] is offered what Orca offers for one it does not know.
#[must_use]
pub fn efforts(agent: &str, model: &str) -> &'static [&'static str] {
    let up_to = |ceiling: &str| {
        let at = EFFORTS.iter().position(|&level| level == ceiling);
        at.map_or(0, |at| at + 1)
    };
    match agent {
        // From `low` to `max`.
        "claude" => &EFFORTS[1..up_to("max")],
        "codex" => {
            &EFFORTS[..up_to(match model {
                "gpt-5.6-sol" | "gpt-5.6-terra" => "ultra",
                "gpt-5.6-luna" => "max",
                "gpt-5.5" | "gpt-5.2-codex" => "xhigh",
                _ => "persistent",
            })]
        }
        "grok" => &EFFORTS[1..up_to(if model == "grok-4.5" { "high" } else { "xhigh" })],
        "codebuddy" => &EFFORTS[..up_to("max")],
        _ => &[],
    }
}

/// What a level of effort is called.
#[must_use]
pub fn effort_name(effort: &str) -> &str {
    match effort {
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        "ultra" => "Ultra",
        "persistent" => "Persistent",
        other => other,
    }
}

/// What is added to the command line of an agent to start it with a level of [`efforts`].
#[must_use]
pub fn effort_arguments(agent: &str, effort: &str) -> Vec<String> {
    match agent {
        "claude" | "codebuddy" => vec!["--effort".to_owned(), effort.to_owned()],
        "grok" => vec!["--reasoning-effort".to_owned(), effort.to_owned()],
        "codex" => vec!["-c".to_owned(), format!("model_reasoning_effort={effort}")],
        _ => Vec::new(),
    }
}

/// Whether the arguments already say how much effort.
#[must_use]
pub fn names_an_effort(agent: &str, arguments: &[String]) -> bool {
    let flags: &[&str] = match agent {
        "claude" | "codebuddy" => &["--effort"],
        "grok" => &["--effort", "--reasoning-effort"],
        "codex" => &["--reasoning-effort"],
        _ => return false,
    };
    arguments.iter().enumerate().any(|(at, argument)| {
        flags.iter().any(|flag| {
            argument == flag
                || argument
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.starts_with('='))
        }) || (agent == "codex"
            && (argument.starts_with("-cmodel_reasoning_effort=")
                || argument.starts_with("--config=model_reasoning_effort=")
                || (matches!(argument.as_str(), "-c" | "--config")
                    && arguments
                        .get(at + 1)
                        .is_some_and(|value| value.starts_with("model_reasoning_effort=")))))
    })
}

/// Whether the arguments already say which model; then nothing is to be chosen.
#[must_use]
pub fn names_a_model(agent: &str, arguments: &[String]) -> bool {
    // `-m` and `-c model=` are options of these only.
    let short = matches!(agent, "codex" | "gemini" | "cursor" | "grok");
    arguments.iter().enumerate().any(|(at, argument)| {
        argument == "--model"
            || argument.starts_with("--model=")
            || (short && argument == "-m")
            || (agent == "codex"
                && matches!(argument.as_str(), "-c" | "--config")
                && arguments
                    .get(at + 1)
                    .is_some_and(|value| value.starts_with("model=")))
    })
}

/// What is added to the command line of an agent to start it with a model of [`models`].
#[must_use]
pub fn model_arguments(agent: &str, model: &str) -> [String; 2] {
    let flag = match agent {
        "codex" | "gemini" | "grok" => "-m",
        _ => "--model",
    };
    [flag.to_owned(), model.to_owned()]
}

#[cfg(test)]
mod tests {
    use super::{
        effort_arguments, efforts, model_arguments, models, names_a_model, names_an_effort,
    };

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_model_is_asked_for_as_each_agent_takes_it() {
        assert_eq!(model_arguments("claude", "opus"), ["--model", "opus"]);
        assert_eq!(model_arguments("codex", "gpt-5.5"), ["-m", "gpt-5.5"]);
        assert!(models("claude").iter().any(|model| model.id == "sonnet"));
        assert_eq!(models("aider"), []);
    }

    #[test]
    fn a_model_of_the_users_arguments_is_left_alone() {
        assert!(names_a_model("claude", &words("--model opus")));
        assert!(names_a_model("claude", &words("--model=opus")));
        assert!(names_a_model("codex", &words("-m gpt-5.5")));
        assert!(names_a_model("codex", &words("-c model=gpt-5.5")));
        assert!(!names_a_model(
            "codex",
            &words("-c model_reasoning_effort=high")
        ));
        assert!(!names_a_model("claude", &words("-c -m")));
    }

    #[test]
    fn an_effort_is_offered_and_asked_for_as_each_agent_takes_it() {
        assert_eq!(
            efforts("claude", "opus"),
            ["low", "medium", "high", "xhigh", "max"]
        );
        assert_eq!(efforts("codex", "gpt-5.6-sol").last(), Some(&"ultra"));
        assert_eq!(efforts("codex", "gpt-5.5").last(), Some(&"xhigh"));
        assert_eq!(efforts("codex", "gpt-9").last(), Some(&"persistent"));
        assert_eq!(efforts("grok", "grok-4.5"), ["low", "medium", "high"]);
        assert_eq!(efforts("aider", "any"), <&[&str]>::default());
        assert_eq!(effort_arguments("claude", "max"), ["--effort", "max"]);
        assert_eq!(
            effort_arguments("codex", "high"),
            ["-c", "model_reasoning_effort=high"]
        );
    }

    #[test]
    fn an_effort_of_the_users_arguments_is_left_alone() {
        assert!(names_an_effort("claude", &words("--effort=low")));
        assert!(names_an_effort(
            "codex",
            &words("-c model_reasoning_effort=high")
        ));
        assert!(names_an_effort("grok", &words("--reasoning-effort low")));
        assert!(!names_an_effort("codex", &words("-c model=gpt-5.5")));
        assert!(!names_an_effort("claude", &words("--effortless")));
    }
}
