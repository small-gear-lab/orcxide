// How each agent takes its first prompt is ported from Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/agent-launch/catalog/tui-agent-config.ts (promptInjectionMode, argvPromptSeparator)
//   src/shared/agent-launch/startup/tui-agent-startup.ts
//   src/shared/agent-launch/startup/argv-prompt-separator.ts
//   src/shared/agent-launch/startup/hermes-startup-query.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The first prompt of an agent.

/// How an agent is given its first prompt when it is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Injection {
    /// As its last argument, after `--` for those that would else read it as an option or a subcommand.
    Argument { separator: bool },
    /// After a flag that keeps the agent running.
    Flag(&'static str),
    /// As the query of `hermes chat`.
    Hermes,
    /// Pasted once the agent takes input.
    Paste,
}

fn injection(agent: &str) -> Injection {
    match agent {
        "claude" | "codebuddy" | "openclaude" | "codex" | "trae" | "omp" | "prime-agent"
        | "minimax-code" | "command-code" | "cursor" | "devin" | "grok" => {
            Injection::Argument { separator: true }
        }
        "pi" | "droid" => Injection::Argument { separator: false },
        "opencode" | "opencode2" | "mimo-code" => Injection::Flag("--prompt"),
        "qoder" | "qoder-cn" | "gemini" | "antigravity" => Injection::Flag("--prompt-interactive"),
        "copilot" => Injection::Flag("-i"),
        "hermes" => Injection::Hermes,
        _ => Injection::Paste,
    }
}

/// What a terminal and a command line can carry of a prompt: no control characters but line ends and tabs.
#[must_use]
pub fn clean_prompt(prompt: &str) -> String {
    let prompt = prompt.replace("\r\n", "\n");
    let kept = prompt
        .chars()
        .filter(|&c| !c.is_control() || matches!(c, '\n' | '\t'));
    kept.collect::<String>().trim().to_owned()
}

/// Whether the prompt goes on the command line of the agent of the catalog; else it is pasted after the start. A
/// prompt that starts with `-` is not put where it could be read as an option.
#[must_use]
pub fn prompt_is_argument(agent: Option<&str>, prompt: &str) -> bool {
    match agent.map(injection) {
        None | Some(Injection::Paste) => false,
        Some(Injection::Argument { separator: true } | Injection::Hermes) => true,
        Some(Injection::Argument { separator: false } | Injection::Flag(_)) => {
            !prompt.starts_with('-')
        }
    }
}

/// Add the prompt to all the other arguments of the agent, when [`prompt_is_argument`].
pub fn add_prompt(agent: Option<&str>, arguments: &mut Vec<String>, prompt: &str) {
    if !prompt_is_argument(agent, prompt) {
        return;
    }
    let Some(agent) = agent else {
        return;
    };
    match injection(agent) {
        Injection::Argument { separator } => {
            // Once options have ended, a second `--` would be the prompt.
            if separator && !arguments.iter().any(|a| a == "--") {
                arguments.push("--".to_owned());
            }
            // It takes a subcommand even after `--`, unless that is not spelt exactly.
            let space = agent == "minimax-code" && !prompt.contains(char::is_whitespace);
            arguments.push(format!("{prompt}{}", if space { " " } else { "" }));
        }
        Injection::Flag(flag) => arguments.extend([flag.to_owned(), prompt.to_owned()]),
        Injection::Hermes => {
            arguments.splice(0..0, ["chat".to_owned(), format!("--query={prompt}")]);
        }
        Injection::Paste => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(agent: &str, before: &[&str], prompt: &str) -> Vec<String> {
        let mut arguments = before.iter().map(ToString::to_string).collect();
        add_prompt(Some(agent), &mut arguments, prompt);
        arguments
    }

    #[test]
    fn each_agent_is_given_its_prompt_its_own_way() {
        assert_eq!(
            added("claude", &["-x"], "- [ ] it"),
            ["-x", "--", "- [ ] it"]
        );
        assert_eq!(added("codex", &["--"], "it"), ["--", "it"]);
        assert_eq!(added("droid", &[], "it"), ["it"]);
        assert_eq!(added("opencode", &[], "it"), ["--prompt", "it"]);
        assert_eq!(added("gemini", &[], "it"), ["--prompt-interactive", "it"]);
        assert_eq!(added("copilot", &[], "it"), ["-i", "it"]);
        assert_eq!(
            added("hermes", &["--tui"], "it"),
            ["chat", "--query=it", "--tui"]
        );
        assert_eq!(added("minimax-code", &[], "help"), ["--", "help "]);
    }

    #[test]
    fn what_could_be_read_as_an_option_is_pasted() {
        assert_eq!(added("droid", &[], "--help"), Vec::<String>::new());
        assert_eq!(added("gemini", &[], "-y"), Vec::<String>::new());
        assert_eq!(added("aider", &[], "it"), Vec::<String>::new());
        assert!(!prompt_is_argument(None, "it"));
        assert!(prompt_is_argument(Some("claude"), "--help"));
    }

    #[test]
    fn a_prompt_keeps_its_lines_and_loses_the_control_characters() {
        assert_eq!(clean_prompt(" a\r\nb\u{1b}[2J\0\tc \n"), "a\nb[2J\tc");
    }
}
