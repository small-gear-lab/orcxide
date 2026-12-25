// The words of a hand-over follow Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/bots/bot-take-over.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot is told of a workspace that its owner handed to it. In English, as all that agents are told.

use std::fmt::Write as _;
use std::path::PathBuf;

/// What the bot is told of a workspace that was handed to it.
pub struct TakeOver {
    pub name: String,
    pub path: PathBuf,
    pub project: Option<String>,
    /// The names of its agents.
    pub agents: Vec<String>,
}

impl TakeOver {
    /// The words, with what the owner asked for, if anything.
    #[must_use]
    pub fn words(&self, goal: &str) -> String {
        let Self {
            name,
            path,
            project,
            agents,
        } = self;
        let path = path.display();
        let project = project
            .as_ref()
            .map_or_default(|project| format!(", project {project}"));
        let team = if agents.is_empty() {
            "It has no agents open.".to_owned()
        } else {
            format!(
                "Its agents keep running and now work for you: {}. `\"$ORCXIDE_CLI\" terminal list --worktree \
                 'path:{path}'` gives each one's handle.",
                agents.join(", ")
            )
        };
        let mut told = format!(
            "[orcxide: your owner just handed you the workspace {name} (path:{path}{project}). It is yours now. Its \
             path is {path}; use full paths under it when pointing at its files (relative paths resolve against your \
             home folder). {team}]"
        );
        let goal = goal.trim();
        if goal.is_empty() {
            let count = match agents.len() {
                0 => String::new(),
                1 => " (1 agent)".to_owned(),
                n => format!(" ({n} agents)"),
            };
            // Writing to a string does not fail.
            let _ = write!(
                told,
                "\n\nYour owner gave no goal for it yet. Run no commands and don't contact its agents. Reply with \
                 exactly this one line and nothing else, then wait: \"I've taken over {name}{count}. What should I \
                 do with it?\""
            );
            return told;
        }
        let ask = if agents.is_empty() {
            "With no agent to ask, read its pull request and commits to see where things stand."
                .to_owned()
        } else {
            format!(
                "Ask each of its agents where things stand: `\"$ORCXIDE_CLI\" orchestration send --to <handle> \
                 --type question --subject 'Taking over {name}' --body-file <file>`; the reply arrives in your mail. \
                 Where there is no handle, read its pull request and commits instead."
            )
        };
        let _ = write!(
            told,
            "\n\n{ask}\n\nThen tell your owner in a few lines where things stand, and start on what they asked.\n\n\
             Your owner's words:\n\n{goal}"
        );
        told
    }
}

#[cfg(test)]
mod tests {
    use super::TakeOver;

    #[test]
    fn without_a_goal_the_bot_is_told_to_ask_and_with_one_to_look() {
        let take_over = TakeOver {
            name: "relay".to_owned(),
            path: "/w/relay".into(),
            project: Some("api".to_owned()),
            agents: vec!["Codex".to_owned()],
        };
        let asks = take_over.words("  ");
        assert!(asks.starts_with(
            "[orcxide: your owner just handed you the workspace relay (path:/w/relay, project api)."
        ));
        assert!(
            asks.contains("\"I've taken over relay (1 agent). What should I do with it?\""),
            "{asks}"
        );
        let told = take_over.words("merge it by Friday");
        assert!(
            told.ends_with("Your owner's words:\n\nmerge it by Friday"),
            "{told}"
        );
        assert!(told.contains("orchestration send --to <handle>"), "{told}");
    }
}
