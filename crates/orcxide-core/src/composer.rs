// The slash commands of the agents, the triggers that complete them, how a path of an image is pasted and which
// commands are typed key by key are ported from Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/native-chat/input/commands/native-chat-slash-commands.ts
//   src/shared/native-chat/input/composer/native-chat-picker-triggers.ts
//   src/shared/terminal/input/image-path-paste.ts
//   src/shared/agent-launch/startup/agent-tui-command-typing.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the field of the chat helps with: names to complete, and files to attach.

use std::path::Path;

/// A command of an agent that starts with `/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: &'static str,
    pub description: &'static str,
    /// Sent by itself it opens a screen of the terminal, which the chat cannot show.
    pub opens_in_terminal: bool,
}

const fn command(
    name: &'static str,
    description: &'static str,
    opens_in_terminal: bool,
) -> SlashCommand {
    SlashCommand {
        name,
        description,
        opens_in_terminal,
    }
}

// The command line programs give no list of them that can be read, so they are written down here.
const CLAUDE: &[SlashCommand] = &[
    command("clear", "Clear conversation history", false),
    command("compact", "Summarize and compact the conversation", false),
    command("init", "Initialize a CLAUDE.md", false),
    command("review", "Review the current changes", false),
    command("usage", "View account usage", true),
    command("status", "View status in Terminal", true),
    command("config", "Open settings in Terminal", true),
    command("help", "Show help in Terminal", true),
    command("resume", "Resume a saved chat", true),
];

const CODEX: &[SlashCommand] = &[
    command("model", "Choose the model and reasoning effort", false),
    command("ide", "Include IDE context", false),
    command("permissions", "Choose what Codex is allowed to do", true),
    command("keymap", "Remap TUI shortcuts", true),
    command("vim", "Toggle Vim mode", false),
    command("experimental", "Toggle experimental features", true),
    command("approve", "Approve one auto-review retry", false),
    command("memories", "Configure memory use", true),
    command("skills", "Manage and use skills", true),
    command("import", "Import setup from Claude Code", false),
    command("hooks", "View lifecycle hooks", false),
    command("review", "Review the current changes", true),
    command("rename", "Rename the current thread", true),
    command("new", "Start a new chat", false),
    command("archive", "Archive this session and exit", false),
    command("delete", "Delete this session and exit", false),
    command("resume", "Resume a saved chat", true),
    command("fork", "Fork the current chat", false),
    command("app", "Continue in Codex Desktop", false),
    command("init", "Create an AGENTS.md file", false),
    command("compact", "Compact the conversation", false),
    command("plan", "Switch to Plan mode", false),
    command("goal", "Set or view the goal", false),
    command("agent", "Switch the active agent thread", false),
    command("side", "Start a side conversation", false),
    command("copy", "Copy the last response as markdown", false),
    command("raw", "Toggle raw scrollback mode", false),
    command("diff", "Show the working diff", false),
    command("mention", "Mention a file", false),
    command("status", "Show session configuration and usage", true),
    command("usage", "View account usage", true),
    command("title", "Configure the terminal title", true),
    command("statusline", "Configure the status line", true),
    command("theme", "Choose a syntax highlighting theme", true),
    command("pets", "Choose or hide the terminal pet", true),
    command("mcp", "List configured MCP tools", false),
    command("plugins", "Browse plugins", true),
    command("logout", "Log out of Codex", false),
    command("exit", "Exit Codex", false),
    command("feedback", "Send logs to maintainers", true),
    command("ps", "List background terminals", false),
    command("stop", "Stop all background terminals", false),
    command("clear", "Clear the terminal and start a new chat", false),
    command("personality", "Choose a communication style", false),
    command("subagents", "Switch the active agent thread", true),
];

/// The commands of `claude` or `codex`.
#[must_use]
pub fn slash_commands(agent: &str) -> &'static [SlashCommand] {
    match agent {
        "claude" => CLAUDE,
        "codex" => CODEX,
        _ => &[],
    }
}

/// The name being typed before the cursor, which can be completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trigger<'a> {
    /// `@`, `/` or `$`.
    pub sigil: char,
    /// What is typed after it.
    pub query: &'a str,
    /// Where the sigil is, in bytes.
    pub start: usize,
}

/// What of `before`, the text up to the cursor, asks to be completed: `@` of a file, `/` of a command or a skill,
/// and `$` of a skill where `agent` calls them so.
#[must_use]
pub fn trigger<'a>(before: &'a str, agent: &str) -> Option<Trigger<'a>> {
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8());
    let word = &before[start..];
    let sigil = word.chars().next()?;
    let query = &word[sigil.len_utf8()..];
    let fits = match sigil {
        '@' => true,
        // A path is not a command; a namespace of skills is.
        '/' => !query.contains('/'),
        // `$HOME`, `$5` and `$(pwd)` are of the shell.
        '$' => {
            let shell = [
                "PATH", "HOME", "USER", "SHELL", "PWD", "TMPDIR", "LANG", "TERM",
            ];
            agent == "codex"
                && query
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_alphabetic() || c == ':')
                && !shell.contains(&query)
        }
        _ => false,
    };
    fits.then_some(Trigger {
        sigil,
        query,
        start,
    })
}

/// The command that `text` is, when it is one and nothing else.
#[must_use]
pub fn bare_command(agent: &str, text: &str) -> Option<&'static SlashCommand> {
    let name = text.trim_end().strip_prefix('/')?;
    slash_commands(agent).iter().find(|c| c.name == name)
}

/// Codex takes a command only when it is typed: a paste of it is read as words.
#[must_use]
pub fn is_typed_command(agent: &str, text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default();
    agent == "codex"
        && text.starts_with('/')
        && !text.contains('\n')
        && slash_commands(agent)
            .iter()
            .any(|c| first.strip_prefix('/') == Some(c.name))
}

/// Whether a terminal agent takes a pasted path of this file as the image itself.
#[must_use]
pub fn is_image(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "bmp"]
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
}

/// The path as it is pasted into a terminal agent, with a backslash before what would split it. None when it holds
/// bytes that a paste would rewrite.
#[must_use]
pub fn pasted_path(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    if path.chars().any(|c| c.is_ascii_control()) {
        return None;
    }
    let mut pasted = String::with_capacity(path.len());
    for c in path.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"_./@:-".contains(c) {
            pasted.push('\\');
        }
        pasted.push(c);
    }
    Some(pasted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_before_the_cursor_is_completed() {
        let of = |before, agent| trigger(before, agent).map(|t| (t.sigil, t.query, t.start));
        assert_eq!(of("@src/ma", "claude"), Some(('@', "src/ma", 0)));
        assert_eq!(of("see\n@", "claude"), Some(('@', "", 4)));
        assert_eq!(of("/com", "claude"), Some(('/', "com", 0)));
        assert_eq!(of("then /skill:x", "claude"), Some(('/', "skill:x", 5)));
        assert_eq!(of("in /usr/lib", "claude"), None);
        assert_eq!(of("mail a@b", "claude"), None);
        assert_eq!(of("@done ", "claude"), None);
        assert_eq!(of("$rev", "codex"), Some(('$', "rev", 0)));
        assert_eq!(of("$HOME", "codex"), None);
        assert_eq!(of("$5", "codex"), None);
        assert_eq!(of("$rev", "claude"), None);
    }

    #[test]
    fn commands_are_known_by_agent() {
        assert!(bare_command("claude", "/status ").is_some_and(|c| c.opens_in_terminal));
        assert!(bare_command("claude", "/clear").is_some_and(|c| !c.opens_in_terminal));
        assert_eq!(bare_command("claude", "/clear it"), None);
        assert!(is_typed_command("codex", "/model"));
        assert!(!is_typed_command("codex", "/usr is full"));
        assert!(!is_typed_command("claude", "/clear"));
    }

    #[test]
    fn a_path_is_pasted_as_one_word() {
        assert!(is_image(Path::new("/a/Shot.PNG")));
        assert!(!is_image(Path::new("/a.png/notes.txt")));
        assert_eq!(
            pasted_path(Path::new("/tmp/a b's (1).png")).as_deref(),
            Some("/tmp/a\\ b\\'s\\ \\(1\\).png")
        );
        assert_eq!(
            pasted_path(Path::new("/tmp/図.png")).as_deref(),
            Some("/tmp/図.png")
        );
        assert_eq!(pasted_path(Path::new("/tmp/a\nb.png")), None);
    }
}
