// The signs that a title of a terminal gives of what an agent does are ported from Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/agent-status/title/agent-title-status.ts
//   src/shared/agent-status/title/agent-title-core.ts
//   src/shared/agent-status/title/agent-title-glyphs.ts
// Which title names the conversation of its agent is ported from commit 2f0351315a:
//   src/shared/agent-status/presentation/agent-row-conversation-name.ts
//   src/shared/agent-status/presentation/plain-shell-title.ts
//   src/shared/agent-status/title/agent-title-decoration.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the title that an agent gives its terminal says, for agents that have no hooks.

/// What a title says an agent does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Titled {
    Working,
    Waiting,
    Idle,
}

/// Whether `word` stands by itself in `text`, not as a part of a longer word or of a path.
fn word_in(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | '\\' | '-');
    text.match_indices(word).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(part)
            && !text[at + word.len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
    })
}

/// The state in `title`, of an agent that goes by one of `names`. A title without a sign says nothing.
pub fn titled(title: &str, names: &[&str]) -> Option<Titled> {
    // The glyphs of Gemini CLI, which other programs copied.
    match title.trim_start().chars().next() {
        Some('\u{270b}') => return Some(Titled::Waiting),
        Some('\u{2726}' | '\u{23f2}') => return Some(Titled::Working),
        Some('\u{25c7}' | '\u{2733}') => return Some(Titled::Idle),
        _ => {}
    }
    // The frames of a spinner: braille, or quarters of a circle.
    if title
        .chars()
        .any(|c| matches!(c, '\u{2800}'..='\u{28ff}' | '\u{25d0}'..='\u{25d3}'))
    {
        return Some(Titled::Working);
    }
    // Words count only beside the name of the agent: a title may as well name a task or a directory.
    let lower = title.to_lowercase();
    if !names
        .iter()
        .any(|name| !name.is_empty() && word_in(&lower, &name.to_lowercase()))
    {
        return None;
    }
    let ending = lower.trim_end().trim_end_matches(']').trim_end();
    if ["action required", "permission", "waiting"]
        .iter()
        .any(|end| ending.ends_with(end))
    {
        Some(Titled::Waiting)
    } else if ["ready", "idle", "done"]
        .iter()
        .any(|word| word_in(&lower, word))
    {
        Some(Titled::Idle)
    } else if ["working", "thinking", "running"]
        .iter()
        .any(|word| word_in(&lower, word))
    {
        Some(Titled::Working)
    } else {
        // Its name alone: at rest.
        Some(Titled::Idle)
    }
}

/// The agents that have titles which only say how they are.
const SYNTHETIC: [&str; 9] = [
    "codex", "cursor", "opencode", "pi", "omp", "droid", "hermes", "devin", "zcode",
];

/// Shells, whose names are no names of conversations.
const SHELLS: [&str; 10] = [
    "bash", "zsh", "sh", "fish", "dash", "ksh", "tcsh", "csh", "nu", "pwsh",
];

/// `title` without the glyphs an agent puts before it to say how it is.
fn undecorated(title: &str) -> &str {
    let glyph = |c: char| {
        matches!(
            c,
            '\u{2733}' | '\u{2726}' | '\u{23f2}' | '\u{25c7}' | '\u{270b}' | '\u{25b2}'
                | '\u{2800}'..='\u{28ff}'
                | '\u{25d0}'..='\u{25d3}'
        )
    };
    let title = title.trim();
    let rest = title.trim_start_matches(glyph);
    let rest = if rest.len() == title.len() {
        title
            .strip_prefix(". ")
            .or_else(|| title.strip_prefix("* "))
            .unwrap_or(title)
    } else {
        rest
    };
    rest.trim()
}

/// Whether `title` only says that `identity` runs, or how it is.
fn identity_status(title: &str, identity: &str) -> bool {
    let Some(rest) = title.strip_prefix(identity) else {
        return false;
    };
    matches!(
        rest,
        "" | " ready"
            | " idle"
            | " done"
            | " working"
            | " thinking"
            | " running"
            | " - action required"
    )
}

/// `ready`, `idle` or `done`, alone or with something in parentheses.
fn status_alone(title: &str) -> bool {
    ["ready", "idle", "done"].iter().any(|word| {
        title.strip_prefix(word).is_some_and(|rest| {
            let rest = rest.trim_start();
            rest.is_empty() || rest.starts_with('(') && rest.ends_with(')')
        })
    })
}

/// A directory, as a terminal without hooks names itself.
fn like_a_directory(title: &str) -> bool {
    title.starts_with(['/', '\\', '~'])
        || !title.contains(char::is_whitespace) && title.contains(['/', '\\'])
}

/// The name of the conversation that `title` gives, of the agent of the id `agent` that goes by `label`.
pub fn conversation_name<'a>(title: &'a str, agent: &str, label: &str) -> Option<&'a str> {
    let name = undecorated(title);
    let lower = name.to_lowercase();
    let label = label.to_lowercase();
    let alias = match agent {
        "claude" => Some("claude code"),
        "gemini" => Some("gemini cli"),
        _ => None,
    };
    let shell = lower.strip_prefix('-').unwrap_or(&lower);
    let numbered = lower
        .strip_prefix("terminal")
        .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()));
    let synthetic = SYNTHETIC.iter().any(|one| {
        let cursor = if *one == "cursor" {
            "cursor agent"
        } else {
            one
        };
        lower == cursor
            || lower == format!("{one} ready")
            || lower == format!("{one} - action required")
    });
    let says_nothing = name.is_empty()
        || lower == "agent"
        || synthetic
        || identity_status(&lower, &label)
        || identity_status(&lower, agent)
        || alias.is_some_and(|alias| identity_status(&lower, alias))
        || status_alone(&lower)
        || numbered
        || SHELLS.contains(&shell)
        || like_a_directory(name);
    (!says_nothing).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_says_what_an_agent_does() {
        let names = ["aider"];
        for (title, state) in [
            ("\u{280b} fix the tests", Some(Titled::Working)),
            ("\u{270b} Action Required", Some(Titled::Waiting)),
            ("\u{2733} a task", Some(Titled::Idle)),
            ("Aider - action required", Some(Titled::Waiting)),
            ("aider: thinking", Some(Titled::Working)),
            ("aider ready", Some(Titled::Idle)),
            ("Aider", Some(Titled::Idle)),
            ("~/work/running", None),
            ("raider waiting", None),
        ] {
            assert_eq!(titled(title, &names), state, "{title}");
        }
    }

    #[test]
    fn a_title_names_a_conversation_unless_it_only_says_who_runs_or_where() {
        let name = |title| super::conversation_name(title, "claude", "Claude");
        assert_eq!(name("\u{2733} Fix the login"), Some("Fix the login"));
        assert_eq!(name("\u{2802} Tidy notes"), Some("Tidy notes"));
        for nothing in [
            "",
            "\u{2733} Claude Code",
            "claude working",
            "Codex ready",
            "Done (3s)",
            "Terminal 2",
            "-zsh",
            "~/work/tool",
            "orca/workspaces",
            "Agent",
        ] {
            assert_eq!(name(nothing), None, "{nothing:?}");
        }
    }
}
