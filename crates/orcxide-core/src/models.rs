// The models of each agent and how one is asked for are ported from Orca (https://github.com/stablyai/orca),
// commit 5958ef38f8c1, under src/shared/agent-session/options/catalog-providers/:
//   agent-session-option-catalog-claude-codex.ts
//   agent-session-option-catalog-gemini-cursor.ts
//   agent-session-option-catalog-grok.ts
//   agent-session-option-catalog-codebuddy.ts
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
    use super::{model_arguments, models, names_a_model};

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
}
