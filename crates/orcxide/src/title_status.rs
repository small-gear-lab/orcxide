// The signs that a title of a terminal gives of what an agent does are ported from Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/agent-status/title/agent-title-status.ts
//   src/shared/agent-status/title/agent-title-core.ts
//   src/shared/agent-status/title/agent-title-glyphs.ts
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
}
