//! What an agent is doing, as its hooks and its end tell it, through one small file for each.

use std::fs;
use std::io;
use std::path::Path;

/// The variable that names the file of the agent in whose terminal a hook runs.
pub const FILE_VARIABLE: &str = "ORCXIDE_STATUS";

/// In the order of how much the user is wanted: the last one counts for a workspace with several agents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// It runs; the agent does not say more.
    #[default]
    Running,
    Done,
    Working,
    Failed,
    /// It asks something.
    Waiting,
}

impl Status {
    pub const fn mark(self) -> &'static str {
        match self {
            Self::Running => "○",
            Self::Done => "✓",
            Self::Working => "●",
            Self::Failed => "✗",
            Self::Waiting => "?",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        match (words.next()?, words.next()) {
            ("running", None) => Some(Self::Running),
            ("working", None) => Some(Self::Working),
            ("waiting", None) => Some(Self::Waiting),
            ("done", None) | ("exited", Some("0")) => Some(Self::Done),
            ("exited", Some(_)) => Some(Self::Failed),
            _ => None,
        }
    }

    pub fn read(file: &Path) -> Option<Self> {
        Self::parse(&fs::read_to_string(file).ok()?)
    }
}

/// `orcxide hook STATE [CODE]`: write what a hook of an agent says.
pub fn report(file: &Path, words: &[String]) -> io::Result<()> {
    let text = words.join(" ");
    if Status::parse(&text).is_none() {
        return Err(io::Error::other(format!("{text:?} is not a status")));
    }
    let beside = file.with_extension("new");
    fs::write(&beside, text)?;
    fs::rename(beside, file)
}

/// The settings that make Claude Code report through `program`; they add to the settings of the user.
pub fn claude_settings(program: &str) -> String {
    let quoted = format!("'{}'", program.replace('\'', r"'\''"));
    let hook = |state: &str, matcher: &str| {
        serde_json::json!([{
            "matcher": matcher,
            "hooks": [{ "type": "command", "command": format!("{quoted} hook {state}") }],
        }])
    };
    serde_json::json!({
        "hooks": {
            "UserPromptSubmit": hook("working", ""),
            "PreToolUse": hook("working", "*"),
            "PostToolUse": hook("working", "*"),
            "Notification": hook("waiting", "permission_prompt"),
            "Stop": hook("done", ""),
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_hooks_write_is_read_back() {
        let file = std::env::temp_dir().join(format!("orcxide-status-{}", std::process::id()));
        report(&file, &["waiting".to_owned()]).expect("write");
        assert_eq!(Status::read(&file), Some(Status::Waiting));
        report(&file, &["exited".to_owned(), "2".to_owned()]).expect("write");
        assert_eq!(Status::read(&file), Some(Status::Failed));
        assert!(report(&file, &["dancing".to_owned()]).is_err());
        let _ = fs::remove_file(&file);
        assert_eq!(Status::read(&file), None);
    }

    #[test]
    fn a_program_with_a_quote_in_its_path_stays_one_word() {
        let settings = claude_settings("/a'b/orcxide");
        assert!(
            settings.contains(r"'/a'\\''b/orcxide' hook waiting"),
            "{settings}"
        );
    }
}
