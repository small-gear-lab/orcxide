// That nothing meant for an agent is typed where the agent does not read follows Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/runtime/rpc/terminal/terminal-agent-send-guard.ts
//   src/renderer/src/lib/agent-session/messaging/paste/agent-exited-shell-check.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether an agent is what reads a terminal. What is written for an agent is written only then: the shell that is
//! left when an agent ends would run it as a command.

use orcxide_core::{AGENTS, agent_of, chat_transcript};
use orcxide_terminal::Session;

use crate::config::AgentsConfig;

/// Programs that run others: by their own name they say nothing about what reads.
const RUNNERS: [&str; 16] = [
    "sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "env", "node", "bun", "deno", "npx", "npm",
    "python", "python3", "nu",
];

/// Who the words are meant for.
pub struct Reader {
    /// The agent; `None` for whichever one is there.
    kind: Option<String>,
    /// Programs that the user starts agents with, by their names, and the agent of each that is of the catalog.
    own: Vec<(String, Option<&'static str>)>,
    /// The name of this program, which is the client of the chats over the protocol.
    client: String,
}

/// The name of the file a word names.
fn name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// The program of the arguments, and the script it runs when it is one that runs scripts.
fn programs<'a>(words: &[&'a str]) -> impl Iterator<Item = (usize, &'a str)> {
    let first = words.first().map(|word| (0, *word));
    let runs = first.is_some_and(|(_, word)| {
        let program = name(word);
        RUNNERS.contains(&program) || program.starts_with("python")
    });
    // Not the code of a command line, whose words are no scripts.
    let script = words
        .get(1)
        .filter(|word| runs && !word.starts_with('-'))
        .map(|word| (1, *word));
    first.into_iter().chain(script)
}

impl Reader {
    pub fn new(agents: &AgentsConfig, orcxide: &str, kind: Option<&str>) -> Self {
        let named = |command: &str| {
            let program = name(command);
            (!RUNNERS.contains(&program)).then(|| program.to_owned())
        };
        let replaced = AGENTS.iter().filter_map(|agent| {
            let line = agents.settings.get(agent.id)?.command.as_deref()?;
            let first = crate::bot_tools::words(line)?.into_iter().next()?;
            Some((named(&first)?, Some(agent.id)))
        });
        let custom = agents
            .custom
            .iter()
            .filter_map(|custom| Some((named(custom.command.first()?)?, None)));
        Self {
            // The account that an agent signs in with is not part of what it is.
            kind: kind.map(|kind| kind.split(':').next().unwrap_or(kind).to_owned()),
            own: replaced.chain(custom).collect(),
            client: name(orcxide).to_owned(),
        }
    }

    /// Whether `agent` is who the words are for: two that keep their conversations alike take them alike.
    fn means(&self, agent: &str) -> bool {
        self.kind.as_deref().is_none_or(|kind| {
            kind == agent
                || chat_transcript(kind).is_some_and(|of| chat_transcript(agent) == Some(of))
        })
    }

    /// Whether the program with these arguments is who is meant. `on_host` when the terminal is that of an SSH host,
    /// where `ssh` passes on what is typed to the agent that it was started for.
    fn is(&self, words: &[&str], on_host: bool) -> bool {
        // What a shell was given to run only names the programs that it waits for, which are looked at themselves.
        // The wrapper that leaves a shell behind its agent is still in front when that agent has just ended.
        if let [shell, flags, ..] = words
            && matches!(name(shell), "sh" | "bash" | "dash" | "zsh" | "ksh" | "fish")
            && flags.starts_with('-')
            && !flags.starts_with("--")
            && flags.contains('c')
        {
            return false;
        }
        if agent_of(words).is_some_and(|agent| self.means(agent)) {
            return true;
        }
        // Agents run by these are not known to the recognition that Orca has.
        if let [runner, script, ..] = words
            && matches!(name(runner), "bun" | "deno")
            && agent_of(&[script]).is_some_and(|agent| self.means(agent))
        {
            return true;
        }
        programs(words).any(|(at, word)| {
            let program = name(word);
            let client = program == self.client
                && words.get(at + 1).is_some_and(|command| {
                    [crate::acp::COMMAND, crate::structured::COMMAND].contains(command)
                })
                && words.get(at + 2).is_some_and(|agent| self.means(agent));
            let own = self.own.iter().any(|(own, agent)| {
                own == program && agent.map_or(self.kind.is_none(), |agent| self.means(agent))
            });
            client || own || on_host && program == "ssh"
        })
    }

    /// Whether the agent reads `session` now, and takes a paste: it has made its prompt ready to be typed into.
    pub fn reads(&self, session: &Session, on_host: bool) -> bool {
        session.takes_paste()
            && session.reading_programs().iter().any(|words| {
                let words: Vec<&str> = words.iter().map(String::as_str).collect();
                self.is(&words, on_host)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(kind: Option<&str>) -> Reader {
        let mut agents = AgentsConfig::default();
        agents
            .settings
            .entry("codex".to_owned())
            .or_default()
            .command = Some("/opt/bin/my-codex --fast".to_owned());
        Reader::new(&agents, "/usr/bin/orcxide", kind)
    }

    #[test]
    fn the_agent_is_told_from_shells_and_other_programs() {
        let claude = reader(Some("claude:work"));
        assert!(claude.is(&["claude", "--resume", "x"], false));
        assert!(claude.is(&["/bin/sh", "/stand-ins/claude"], false));
        for other in [
            &["bash"][..],
            &["-zsh"],
            &["sh", "-c", "claude"],
            // The wrapper that leaves a shell behind, whose words name the agent.
            &[
                "sh",
                "-c",
                "\"$@\"; exec $1",
                "orcxide",
                "bash -l",
                "hook",
                "/bin/claude",
            ],
            &["vim", "claude"],
            &["cat"],
            &["python3"],
            &["codex"],
            &["ssh", "box"],
        ] {
            assert!(!claude.is(other, false), "{other:?}");
        }
        assert!(claude.is(&["/usr/bin/ssh", "box"], true));
        assert!(reader(None).is(&["codex"], false));
        assert!(reader(Some("omp")).is(&["bun", "/h/.bun/bin/omp"], false));
    }

    #[test]
    fn the_client_of_the_protocol_and_the_command_of_the_user_read_for_their_agent() {
        let client = ["/usr/bin/orcxide", "acp", "gemini", "--", "gemini"];
        assert!(reader(Some("gemini")).is(&client, false));
        assert!(!reader(Some("claude")).is(&client, false));
        assert!(!reader(None).is(&["/usr/bin/orcxide", "hook", "exited", "1"], false));
        assert!(reader(Some("codex")).is(&["/opt/bin/my-codex", "--fast"], false));
        assert!(!reader(Some("claude")).is(&["/opt/bin/my-codex"], false));
    }
}
