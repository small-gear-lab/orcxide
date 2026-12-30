// The slash commands of a structured chat, which of them the chat runs and what it says where it does not follow
// Orca (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/shared/agent-session/view/structured-agent-session-slash-menu.ts
//   src/shared/agent-session/view/structured-agent-session-composer.ts
//   src/shared/agent-session/failures/structured-agent-session-composer-failure.ts
//   src/shared/agent-session/failures/agent-session-write-notice-copy.ts
//   src/main/claude/structured/dispatch/claude-structured-dispatch-content.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The slash commands of a structured chat. Its client has no terminal interface, so the menu and what is typed are
//! not those of a chat in a terminal. A word that is no command of the chat goes to the agent.

use crate::i18n::{tr, trf};

/// What the chat offers itself, with what each is for, in the order of the menu.
pub(in crate::workbench) fn menu(agent: &str) -> Vec<(&'static str, &'static str)> {
    let codex = agent == "codex";
    let mut offered = vec![("plan", "Switch to Plan mode")];
    if codex {
        offered.push(("default", "Switch to Build mode"));
    }
    offered.push(("mcp", "Manage MCP servers"));
    if codex {
        offered.push(("new", "Start a new chat"));
    }
    offered.extend([
        ("model", "Choose the model"),
        ("effort", "Choose reasoning effort"),
        ("clear", "Clear conversation context"),
        ("compact", "Compact conversation context"),
    ]);
    // Codex has no parser for it: its model takes the words.
    if codex {
        offered.push(("goal", "Set or view the goal"));
    }
    offered.extend([
        ("resume", "Open Agent Session History"),
        ("usage", "Show account and usage for this chat"),
        ("fork", "Fork this chat from its latest response"),
        ("side", "Ask a side question in a fork beside this chat"),
        ("btw", "Ask a side question in a fork beside this chat"),
    ]);
    offered
}

/// What stands in the way of a command.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::workbench) struct Held {
    /// A turn runs.
    pub working: bool,
    /// A question or a permission request stands.
    pub asked: bool,
}

/// What becomes of what was written.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::workbench) enum Typed {
    /// The agent gets the words.
    Message,
    /// The client of the chat takes this line as a command.
    Run(String),
    /// It is not sent, and this is said.
    Refused(String),
    /// The choices of `model` or `effort` are offered in the field.
    Choose(&'static str),
    /// The MCP servers are shown.
    Servers,
    /// The past sessions are shown, searched for these words.
    Sessions(String),
}

/// The value among `choices` of names and labels that `typed` names; `typed` itself when it names none, which the
/// agent then refuses.
fn chosen(agent: &str, typed: &str, choices: &[(String, String)]) -> String {
    let wanted = typed.to_lowercase();
    // Claude's rows read `Opus`; its official `Claude Opus` is taken too.
    let bare = if agent == "claude" {
        wanted.strip_prefix("claude ").unwrap_or(&wanted)
    } else {
        &wanted
    };
    choices
        .iter()
        .find(|(value, label)| {
            value.to_lowercase() == wanted
                || [wanted.as_str(), bare].contains(&label.to_lowercase().as_str())
        })
        .map_or_else(|| typed.to_owned(), |(value, _)| value.clone())
}

/// What the chat of `agent` does with `text`. `choices` are those of the command that is written, and `own` says
/// whether the user or the project has a command of a name.
pub(in crate::workbench) fn typed(
    agent: &str,
    text: &str,
    choices: &[(String, String)],
    held: Held,
    own: impl Fn(&str) -> bool,
) -> Typed {
    let Some(command) = text.trim_end().strip_prefix('/') else {
        return Typed::Message;
    };
    let (word, argument) = command
        .split_once(char::is_whitespace)
        .unwrap_or((command, ""));
    let argument = argument.trim();
    let word = word.to_lowercase();
    // Codex does not parse `/new`: it is the chat's `clear`.
    let name = if agent == "codex" && word == "new" {
        "clear"
    } else {
        word.as_str()
    };
    // The reset commands of Claude Code would change the conversation behind the chat.
    if agent == "claude" && matches!(name, "reset" | "new") && !own(name) {
        return Typed::Refused(trf(
            "This command isn't available in {} chats, so it was not sent.",
            &["Claude"],
        ));
    }
    let conversation = matches!(name, "clear" | "compact");
    // Other commands take one line; a longer message that starts with their name is for the agent.
    if argument.contains('\n') && !conversation && name != "plan" {
        return Typed::Message;
    }
    let run = |line: String| {
        if held.asked {
            Typed::Refused(tr("Answer the question or approval first.").to_owned())
        } else {
            Typed::Run(line)
        }
    };
    match name {
        "mcp" => Typed::Servers,
        "resume" => Typed::Sessions(argument.to_owned()),
        "model" if argument.is_empty() => Typed::Choose("model"),
        "effort" if argument.is_empty() => Typed::Choose("effort"),
        "model" | "effort" => run(format!("/{name} {}", chosen(agent, argument, choices))),
        "plan" if argument.is_empty() => run("/plan".to_owned()),
        "plan" => run(format!("/plan {argument}")),
        "default" if agent == "codex" && argument.is_empty() => run("/default".to_owned()),
        "clear" | "compact" => {
            let instructs = agent == "claude" && name == "compact";
            if !argument.is_empty() && !instructs {
                Typed::Refused(trf("Use /{} without arguments.", &[&word]))
            } else if held.asked {
                Typed::Refused(
                    if name == "clear" {
                        tr("Answer the agent's question or approval, then run /clear.")
                    } else {
                        tr("Answer the agent's question or approval, then run /compact.")
                    }
                    .to_owned(),
                )
            } else if held.working {
                let when = if name == "clear" {
                    tr("Run /clear when it's done.")
                } else {
                    tr("Run /compact when it's done.")
                };
                Typed::Refused(format!("{} {when}", tr("The agent is still working.")))
            } else if argument.is_empty() {
                Typed::Run(format!("/{name}"))
            } else {
                Typed::Run(format!("/{name} {argument}"))
            }
        }
        _ => Typed::Message,
    }
}

#[cfg(test)]
mod tests {
    use super::{Held, Typed, menu, typed};

    fn of(agent: &str, text: &str, held: Held) -> Typed {
        let choices = [("opus".to_owned(), "Opus".to_owned())];
        typed(agent, text, &choices, held, |_| false)
    }

    #[test]
    fn the_menu_has_no_command_of_the_terminal_interface() {
        for agent in ["claude", "codex"] {
            for (name, _) in menu(agent) {
                assert!(!["status", "config", "help", "review", "rename"].contains(&name));
            }
        }
    }

    #[test]
    fn a_model_is_named_by_its_value_or_its_label() {
        let idle = Held::default();
        let run = Typed::Run("/model opus".to_owned());
        assert_eq!(of("claude", "/model Claude Opus", idle), run);
        assert_eq!(of("claude", "/model", idle), Typed::Choose("model"));
    }

    #[test]
    fn a_conversation_is_not_cleared_under_a_turn() {
        let working = Held {
            working: true,
            asked: false,
        };
        assert!(matches!(of("codex", "/new", working), Typed::Refused(_)));
        assert!(matches!(of("codex", "/clear", working), Typed::Refused(_)));
        let idle = Held::default();
        assert_eq!(of("codex", "/new", idle), Typed::Run("/clear".to_owned()));
        assert!(matches!(of("codex", "/compact x", idle), Typed::Refused(_)));
        let compact = Typed::Run("/compact the tests".to_owned());
        assert_eq!(of("claude", "/compact the tests", idle), compact);
    }

    #[test]
    fn other_words_go_to_the_agent_and_a_reset_does_not() {
        let idle = Held::default();
        assert_eq!(of("claude", "/init", idle), Typed::Message);
        assert_eq!(of("codex", "/goal ship it", idle), Typed::Message);
        assert!(matches!(of("claude", "/reset", idle), Typed::Refused(_)));
    }
}
