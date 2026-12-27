// What a look-around run may do follows Orca (https://github.com/stablyai/orca), commits 51bdb5677 and
// 544803b9c3fb (the shell wrapper of Codex):
//   src/main/bots/bot-look-around-policy.ts
//   src/main/bots/look-around/bot-look-around-shell-syntax.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a look-around run may do: read. It is checked where tools are called, never by asking the model. Anything
//! not listed is refused.

/// Read-only commands, by program and then subcommand words; the subcommand must come first.
const READ_COMMANDS: [(&str, &[&[&str]]); 3] = [
    (
        "orcxide",
        &[
            &["bot", "list"],
            &["bot", "show"],
            &["bot", "templates"],
            &["bot", "item", "list"],
            &["bot", "item", "show"],
            &["bot", "suggest"],
            &["automation", "list"],
            &["automation", "show"],
            &["repo", "list"],
            &["worktree", "ps"],
            &["worktree", "list"],
        ],
    ),
    (
        "gh",
        &[
            &["pr", "view"],
            &["pr", "list"],
            &["pr", "checks"],
            &["pr", "diff"],
            &["issue", "view"],
            &["issue", "list"],
            &["run", "view"],
            &["run", "list"],
        ],
    ),
    (
        "git",
        &[
            &["log"],
            &["show"],
            &["diff"],
            &["status"],
            &["branch"],
            &["rev-parse"],
            &["ls-files"],
        ],
    ),
];

/// Claude tools that only read, or only look up other tools.
const READ_TOOLS: [&str; 6] = ["Read", "Grep", "Glob", "LS", "TodoWrite", "ToolSearch"];

/// Whether the word of this program makes an otherwise-read command write, run something, or send something.
fn refused_argument(program: &str, word: &str) -> bool {
    // A single-dash word that names one of `letters`, bundled or not.
    let short = |letters: &[char]| {
        word.strip_prefix('-')
            .is_some_and(|rest| !rest.starts_with('-') && rest.contains(letters))
    };
    let long = |names: &[&str]| {
        word.strip_prefix("--")
            .is_some_and(|rest| names.iter().any(|name| rest.starts_with(name)))
    };
    match program {
        "gh" => long(&["method", "input", "field", "raw-field"]) || short(&['X', 'f', 'F']),
        // Output files, external programs, and pathspec magic.
        "git" => {
            word.starts_with("-c")
                || short(&['o'])
                || long(&[
                    "output",
                    "exec",
                    "ext-diff",
                    "textconv",
                    "upload-pack",
                    "receive-pack",
                ])
                || word.starts_with(':')
        }
        _ => false,
    }
}

fn not_a_read(what: &str) -> String {
    format!("Looking around can only read: {what}. Suggest this as a next step instead.")
}

fn syntax(what: &str) -> String {
    format!(
        "Looking around runs plain reads, chained only with ;, && or || and ending at most in 2>&1: {what} isn't \
         allowed. Use plain words or 'single quotes'."
    )
}

const fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | ':' | '=' | '@' | ',' | '+' | '-')
}

/// Words: plain ones, or single-quoted text. None for anything else, so no shell syntax reaches the checks.
fn words(command: &str) -> Option<Vec<&str>> {
    let mut words = Vec::new();
    let mut rest = command.trim_start_matches([' ', '\t']);
    while !rest.is_empty() {
        let (word, after) = if let Some(quoted) = rest.strip_prefix('\'') {
            let (word, after) = quoted.split_once('\'')?;
            if word.contains(['\n', '\r']) {
                return None;
            }
            (word, after)
        } else {
            let end = rest.find([' ', '\t']).unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            if word.starts_with('=') || !word.chars().all(plain) {
                return None;
            }
            (word, after)
        };
        if !after.is_empty() && !after.starts_with([' ', '\t']) {
            return None;
        }
        words.push(word);
        rest = after.trim_start_matches([' ', '\t']);
    }
    Some(words)
}

/// The command split at `;`, `&&` and `||` outside single quotes.
fn chain_parts(command: &str) -> Vec<&str> {
    let bytes = command.as_bytes();
    let mut parts = Vec::new();
    let (mut start, mut at, mut quoted) = (0, 0, false);
    while at < bytes.len() {
        let byte = bytes[at];
        if byte == b'\'' {
            quoted = !quoted;
        } else if !quoted {
            let double = matches!(byte, b'&' | b'|') && bytes.get(at + 1) == Some(&byte);
            if byte == b';' || double {
                parts.push(command[start..at].trim_matches([' ', '\t']));
                at += usize::from(double);
                start = at + 1;
            }
        }
        at += 1;
    }
    parts.push(command[start..].trim_matches([' ', '\t']));
    parts
}

/// The shell syntax that kept the part from splitting into plain words.
fn syntax_refusal(part: &str) -> String {
    let mut unquoted = String::new();
    let mut quoted = false;
    for c in part.chars() {
        if c == '\'' {
            quoted = !quoted;
            unquoted.push(c);
        } else if !quoted {
            unquoted.push(c);
        }
    }
    let named = [
        (['\n', '\r'].as_slice(), "a second line"),
        (&['"'], "double quotes (use 'single quotes')"),
        (&['|'], "a pipe"),
        (&['>', '<'], "a redirect"),
        (&['&'], "running in the background"),
        (&['$', '`'], "expansion"),
    ];
    let found = named.iter().find(|(chars, _)| unquoted.contains(*chars));
    let word = || {
        let odd = unquoted
            .split([' ', '\t'])
            .find(|word| !word.is_empty() && !word.chars().all(plain));
        format!("\"{}\"", odd.unwrap_or(part))
    };
    syntax(&found.map_or_else(word, |(_, name)| (*name).to_owned()))
}

/// gh reads only github.com: any other repository or URL names a host it would contact.
fn stays_on_github(args: &[&str]) -> bool {
    let repository = |text: &str| {
        let text = text.strip_prefix("github.com/").unwrap_or(text);
        let name = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        text.split_once('/')
            .is_some_and(|(owner, repo)| name(owner) && name(repo))
    };
    let mut previous = "";
    args.iter().all(|&word| {
        let value = matches!(previous, "-R" | "--repo");
        previous = word;
        if value {
            return repository(word);
        }
        if let Some(named) = word.strip_prefix("--repo=") {
            return repository(named);
        }
        // `--web` opens a browser on the owner's machine; `-Rhost/o/r` or a bundle hides a value.
        let bundled = word
            .strip_prefix('-')
            .is_some_and(|rest| !rest.starts_with('-') && rest.contains(['R', 'w']));
        if word == "--web" || word.starts_with("--web=") || (bundled && word != "-R") {
            return false;
        }
        !word.contains("://") || word.starts_with("https://github.com/")
    })
}

fn part_refusal(part: &str) -> Option<String> {
    let read = ["2>&1", "2>/dev/null"]
        .iter()
        .find_map(|end| {
            let before = part.strip_suffix(end)?;
            before.ends_with([' ', '\t']).then_some(before.trim_end())
        })
        .unwrap_or(part);
    // What a bot is told names its own program by a variable.
    let own = ["\"$ORCXIDE_CLI\" ", "$ORCXIDE_CLI "]
        .iter()
        .find_map(|name| read.strip_prefix(name))
        .map(|rest| format!("orcxide {rest}"));
    let read = own.as_deref().unwrap_or(read);
    let Some(parsed) = words(read) else {
        return Some(syntax_refusal(read));
    };
    let Some((&program, rest)) = parsed.split_first() else {
        return Some(not_a_read("an empty command runs nothing"));
    };
    let path = READ_COMMANDS
        .iter()
        .find(|(name, _)| *name == program)
        .and_then(|(_, paths)| paths.iter().find(|path| rest.starts_with(path)));
    let Some(path) = path else {
        let sub: Vec<&str> = rest
            .iter()
            .copied()
            .take_while(|word| {
                !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            })
            .take(3)
            .collect();
        let what = [&[program], sub.as_slice()].concat().join(" ");
        return Some(not_a_read(&format!("\"{what}\" isn't a read")));
    };
    let name = [&[program], *path].concat().join(" ");
    let args = &rest[path.len()..];
    if let Some(refused) = args.iter().find(|word| refused_argument(program, word)) {
        let label = refused
            .split_once('=')
            .filter(|_| refused.starts_with("--"));
        let label = label.map_or(*refused, |(flag, _)| flag);
        return Some(not_a_read(&format!(
            "\"{label}\" makes \"{name}\" more than a read"
        )));
    }
    if program == "gh" && !stays_on_github(args) {
        return Some(not_a_read(&format!(
            "\"{name}\" may only read github.com, without --web"
        )));
    }
    let listing = |word: &&str| matches!(*word, "-a" | "-r" | "--all" | "--remotes");
    if path == &["branch"].as_slice() && !args.iter().all(listing) {
        return Some(not_a_read("\"git branch\" may only list branches"));
    }
    None
}

/// One word as shlex joins it: runs of 'single quotes', "double quotes" without expansion, and `\'`.
fn shlex_word(word: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = word;
    // Two single-quoted runs that touch are read as one quote by zsh, so they are refused.
    let mut single = false;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('\'') {
            let (run, after) = after.split_once('\'')?;
            if single {
                return None;
            }
            out.push_str(run);
            (rest, single) = (after, true);
        } else if let Some(after) = rest.strip_prefix("\\'") {
            out.push('\'');
            (rest, single) = (after, false);
        } else {
            let mut chars = rest.strip_prefix('"')?.char_indices();
            let end = loop {
                let (at, c) = chars.next()?;
                match c {
                    '"' => break at,
                    '$' | '`' | '!' => return None,
                    '\\' => match chars.next()?.1 {
                        escaped @ ('"' | '\\') => out.push(escaped),
                        _ => return None,
                    },
                    c => out.push(c),
                }
            };
            (rest, single) = (&rest[end + 2..], false);
        }
    }
    Some(out)
}

/// The command that a shell wrapper of Codex runs, `/bin/bash -lc <command>`, to be checked whole. Only a bare
/// shell name or a system path may come before it, or that could itself run something.
pub fn unwrap_shell(command: &str) -> Option<String> {
    let (shell, rest) = command.split_once([' ', '\t'])?;
    let shell = ["/usr/local/bin/", "/usr/bin/", "/bin/"]
        .iter()
        .find_map(|at| shell.strip_prefix(at))
        .unwrap_or(shell);
    if !matches!(shell, "sh" | "bash" | "zsh") {
        return None;
    }
    let (flag, word) = rest
        .trim_start_matches([' ', '\t'])
        .split_once([' ', '\t'])?;
    matches!(flag, "-c" | "-lc")
        .then(|| shlex_word(word.trim_start_matches([' ', '\t'])))
        .flatten()
}

/// Why a shell command is not reads the run may make, or nothing when it is: each part of a chain is held to the
/// same rules, and one refused part refuses the whole command.
#[must_use]
pub fn look_command_refusal(command: &str) -> Option<String> {
    let command = command.trim_matches([' ', '\t']);
    let unwrapped = unwrap_shell(command);
    let command = unwrapped.as_deref().unwrap_or(command);
    let invisible = |c: char| {
        (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
            || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}')
    };
    if command.contains(invisible) {
        return Some(syntax("a control or invisible character"));
    }
    if let Some(curly) = command
        .chars()
        .find(|c| ('\u{2013}'..='\u{201e}').contains(c))
    {
        return Some(syntax(&format!(
            "a curly quote or dash (\"{curly}\"; use straight ' and -)"
        )));
    }
    let parts = chain_parts(command);
    let many = parts.len() > 1;
    parts.iter().find_map(|part| {
        let refusal = part_refusal(part)?;
        let shown = if part.is_empty() { "(empty)" } else { part };
        Some(if many {
            format!("{refusal} Refused part: {shown}")
        } else {
            refusal
        })
    })
}

/// The answer before a tool of Claude is used: nothing when it may be, else why not.
#[must_use]
pub fn look_tool_refusal(tool: &str, command: Option<&str>) -> Option<String> {
    if READ_TOOLS.contains(&tool) {
        return None;
    }
    if tool == "Bash" {
        return command.map_or_else(
            || Some(not_a_read("the command is missing")),
            look_command_refusal,
        );
    }
    Some(format!(
        "Looking around can only read: the {tool} tool isn't allowed. Reads run through Read, Grep, Glob or Bash; \
         suggest anything else as a next step instead."
    ))
}

#[cfg(test)]
mod tests {
    use super::{look_command_refusal, look_tool_refusal};

    #[test]
    fn only_listed_reads_run() {
        for read in [
            "gh pr view 12 --repo o/r",
            "gh pr list -R github.com/o/r --json number,title 2>&1",
            "git log --oneline ; git status",
            "git branch -a && orcxide bot item list",
            "\"$ORCXIDE_CLI\" bot suggest --title 'Review it' --why 'Asked; today' --ask 'Please review'",
            "orcxide worktree ps || orcxide repo list 2>/dev/null",
            "/bin/bash -lc 'git status'",
            "bash -c \"gh pr list\"",
            "/bin/zsh -lc 'orcxide bot suggest --title '\\''Review it'\\'''",
        ] {
            assert_eq!(look_command_refusal(read), None, "{read}");
        }
        for write in [
            "gh pr merge 12",
            "gh pr view 12 --web",
            "gh pr view 12 -R evil.example/o/r",
            "gh pr view https://evil.example/o/r/pull/1",
            "gh run view 1 -XPOST",
            "gh api repos/o/r",
            "git push",
            "git log --output=x",
            "git diff -o x",
            "git -c core.pager=sh log",
            "git branch new",
            "git log > x",
            "git log | sh",
            "git log $(touch x)",
            "git log \"--output=x\"",
            "git log\ntouch x",
            "git status; touch x",
            "git status & touch x",
            "orcxide bot item done 1",
            "orcxide bot create x",
            "orcxide automation add x",
            "FOO=1 gh pr list",
            "./gh pr list",
            "cd /tmp",
            "git show \u{2018}x\u{2019}",
            "",
            "/bin/bash -lc 'git push'",
            "./bash -lc 'git status'",
            "bash -lc 'git status' x",
            "bash -lc \"git log $(touch x)\"",
        ] {
            assert!(look_command_refusal(write).is_some(), "{write}");
        }
    }

    #[test]
    fn only_tools_that_read_are_allowed() {
        assert_eq!(look_tool_refusal("Read", None), None);
        assert_eq!(look_tool_refusal("Bash", Some("git status")), None);
        for tool in ["Write", "Edit", "WebFetch", "Task", "mcp__x__y", "Bash"] {
            assert!(look_tool_refusal(tool, None).is_some(), "{tool}");
        }
    }
}
