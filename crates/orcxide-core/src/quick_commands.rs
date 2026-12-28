// What a quick command is, how it is tidied and what is entered for it follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/terminal/quick-commands/terminal-quick-command-types.ts
//   src/shared/terminal/quick-commands/terminal-quick-commands.ts
//   src/shared/terminal/quick-commands/terminal-quick-command-project-scope.ts
//   src/shared/terminal/quick-commands/terminal-quick-command-search.ts (commit ac959917b)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Quick commands: a command for the shell, or a prompt for an agent, saved to be run with one click.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The longest label and the longest command, counted in UTF-16 units as Orca does.
pub const LABEL_LIMIT: usize = 80;
pub const COMMAND_LIMIT: usize = 4000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuickAction {
    #[default]
    TerminalCommand,
    AgentPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuickCommand {
    pub label: String,
    pub action: QuickAction,
    pub command: String,
    pub append_enter: bool,
    /// The agent that is asked, as the window names it: `claude`, or `claude:work` for an account.
    pub agent: Option<String>,
    pub prompt: String,
    /// The primary checkout of the one project it is for; every project without it.
    pub repository: Option<PathBuf>,
}

impl Default for QuickCommand {
    fn default() -> Self {
        Self {
            label: String::new(),
            action: QuickAction::TerminalCommand,
            command: String::new(),
            append_enter: true,
            agent: None,
            prompt: String::new(),
            repository: None,
        }
    }
}

/// The start of `text` of at most `limit` UTF-16 units, with no character cut in two.
fn cut(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        units += character.len_utf16();
        if units > limit {
            return &text[..at];
        }
    }
    text
}

impl QuickCommand {
    /// As it is saved: the label without blanks around it, and no text longer than the limits.
    #[must_use]
    pub fn tidied(mut self) -> Self {
        self.label = cut(self.label.trim(), LABEL_LIMIT).trim_end().to_owned();
        self.command = cut(&self.command, COMMAND_LIMIT).trim_end().to_owned();
        self.prompt = self.prompt.trim_end().to_owned();
        // What belongs to the other action is not kept.
        match self.action {
            QuickAction::TerminalCommand => {
                self.agent = None;
                self.prompt.clear();
            }
            QuickAction::AgentPrompt => {
                self.command.clear();
                self.append_enter = true;
            }
        }
        self
    }

    /// The command, or the prompt.
    #[must_use]
    pub fn body(&self) -> &str {
        match self.action {
            QuickAction::TerminalCommand => &self.command,
            QuickAction::AgentPrompt => &self.prompt,
        }
    }

    /// Whether it has all that it needs to be run.
    #[must_use]
    pub fn complete(&self) -> bool {
        !self.label.trim().is_empty()
            && !self.body().trim().is_empty()
            && (self.action == QuickAction::TerminalCommand || self.agent.is_some())
    }

    /// Whether it is offered in a workspace of `repository`.
    #[must_use]
    pub fn offered_in(&self, repository: Option<&Path>) -> bool {
        self.repository
            .as_deref()
            .is_none_or(|own| repository == Some(own))
    }

    /// What is entered into a shell. Each line of a quick command is a command of its own, so they are joined into
    /// one list: a program in the foreground must not read the later lines as its input.
    #[must_use]
    pub fn input(&self, enter: bool) -> String {
        let mut text = if self.command.contains(['\n', '\r']) {
            let lines = self.command.split(['\n', '\r']).map(str::trim);
            lines
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("; ")
        } else {
            self.command.clone()
        };
        if enter {
            text.push('\r');
        }
        text
    }
}

/// How long a search may be; a longer one finds nothing.
const QUERY_LIMIT: usize = 2 * 1024;

/// The places in `commands` of those that `query` finds, the best first. The label counts before the agent, and
/// that before what is entered.
#[must_use]
pub fn search_quick_commands(commands: &[QuickCommand], query: &str) -> Vec<usize> {
    if query.len() > QUERY_LIMIT {
        return Vec::new();
    }
    let query = searched(query);
    if query.is_empty() {
        return (0..commands.len()).collect();
    }
    let mut found: Vec<(usize, usize)> = commands
        .iter()
        .enumerate()
        .filter_map(|(at, command)| {
            let label = score(&query, &command.label, 0);
            let agent = (command.action == QuickAction::AgentPrompt)
                .then(|| score(&query, command.agent.as_deref().unwrap_or_default(), 200))
                .flatten();
            let body = score(&query, command.body(), 400);
            let best = [label, agent, body].into_iter().flatten().min()?;
            Some((best, at))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, at)| at).collect()
}

/// In lower case, with one space where there is white space and none around.
fn searched(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

fn score(query: &str, candidate: &str, base: usize) -> Option<usize> {
    let candidate = searched(candidate);
    if candidate == query {
        return Some(base);
    }
    if candidate.starts_with(query) {
        return Some(base + 50);
    }
    if let Some(at) = candidate.find(&format!(" {query}")) {
        return Some(base + 100 + at);
    }
    candidate.find(query).map(|at| base + 200 + at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(text: &str) -> QuickCommand {
        QuickCommand {
            label: "Test".to_owned(),
            command: text.to_owned(),
            ..QuickCommand::default()
        }
    }

    #[test]
    fn lines_are_joined_and_enter_is_added_when_asked() {
        assert_eq!(command("ls").input(true), "ls\r");
        assert_eq!(command("ls").input(false), "ls");
        assert_eq!(command("cd a\r\n\n  make  \n").input(true), "cd a; make\r");
    }

    #[test]
    fn texts_are_tidied_and_cut_without_cutting_a_character() {
        let long = QuickCommand {
            label: format!("  {}🎉 ", "a".repeat(LABEL_LIMIT - 1)),
            prompt: "left over".to_owned(),
            agent: Some("claude".to_owned()),
            ..command("ls  \n")
        }
        .tidied();
        assert_eq!(long.label, "a".repeat(LABEL_LIMIT - 1));
        assert_eq!(long.command, "ls");
        assert_eq!((long.agent, long.prompt.as_str()), (None, ""));
    }

    #[test]
    fn a_command_of_a_project_is_offered_there_alone() {
        let mut own = command("ls");
        assert!(own.offered_in(None));
        own.repository = Some("/work/a".into());
        assert!(own.offered_in(Some(Path::new("/work/a"))));
        assert!(!own.offered_in(Some(Path::new("/work/b"))));
        assert!(!own.offered_in(None));
    }

    #[test]
    fn what_is_not_complete_is_not_run() {
        assert!(command("ls").complete());
        assert!(!command("  ").complete());
        let asked = QuickCommand {
            action: QuickAction::AgentPrompt,
            prompt: "look".to_owned(),
            ..command("")
        };
        assert!(!asked.complete());
    }

    #[test]
    fn a_search_finds_the_label_before_what_is_entered() {
        let command = |label: &str, command: &str| QuickCommand {
            label: label.to_owned(),
            command: command.to_owned(),
            ..QuickCommand::default()
        };
        let commands = [
            command("Serve", "cargo test"),
            command("Run the Tests", "make"),
            command("Test", "true"),
        ];
        assert_eq!(search_quick_commands(&commands, "  "), [0, 1, 2]);
        assert_eq!(search_quick_commands(&commands, "TEST"), [2, 1, 0]);
        assert_eq!(search_quick_commands(&commands, "the   tests"), [1]);
        assert_eq!(search_quick_commands(&commands, "nothing").len(), 0);
        assert_eq!(search_quick_commands(&commands, &"t".repeat(3000)).len(), 0);
    }
}
