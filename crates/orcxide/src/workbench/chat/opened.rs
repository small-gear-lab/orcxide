// Which pull requests the commands of a turn opened, and which commands may have changed one, follow Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/native-chat/tools/native-chat-opened-pull-requests.ts
//   src/shared/native-chat/tools/native-chat-shell-heredocs.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pull requests that the agent opened, read from its commands and what they printed.

use std::sync::LazyLock;

use orcxide_core::Message;
use regex::Regex;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid expression")
}

/// Where a shell starts a command, past `NAME=value` assignments and wrappers like `timeout 60`. A create command
/// anywhere else, as in `echo "gh pr create"`, is text.
static CREATE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?:^|[;&|({`\n]|\b(?:do|then|else)\s)\s*(?:(?:\w+=\S*|env|time|nohup|timeout\s+\S+)\s+)*",
        r"gh\s+pr\s+create\b",
    ))
});
/// Quoted strings, comments and escapes are text that a command carries.
static QUOTED_OR_COMMENT: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"(?m)'[^']*'|"(?:\\(?s:.)|[^"\\])*"|(^|[\s;&|(])#[^\n]*|\\\n|\\(?s:.)"#)
});
static HEREDOC: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?:^|[^<])<<(-?)[ \t]*\\?["']?([A-Za-z_][\w-]*)"#));
/// Commands that print the addresses of other pull requests, so what is printed beside them proves nothing.
static LISTS: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\bgh\s+(?:pr\s+(?:list|status)|search\s+prs|api)\b"));
static SEPARATOR: LazyLock<Regex> = LazyLock::new(|| regex(r"&&|\|\||[;|\n]"));
static URL_LINE: LazyLock<Regex> = LazyLock::new(|| regex(r"(?m)^[ \t]*(https?://\S+)[ \t]*\r?$"));
static CHANGES: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"\b(?:git(?:\s+-[Cc]\s+\S+)*\s+push|gh\s+pr\s+(?:merge|edit|close|reopen|ready))\b")
});

/// A script without the bodies of its here-documents, and each body with the line that declared it.
fn heredocs(script: &str) -> (String, Vec<(String, String)>) {
    let mut code = String::new();
    let mut bodies = Vec::new();
    let mut lines = script.split_inclusive('\n');
    while let Some(line) = lines.next() {
        code.push_str(line);
        for found in HEREDOC.captures_iter(line) {
            let tabs = &found[1] == "-";
            let mut body = String::new();
            for inner in lines.by_ref() {
                let mut end = inner.trim_end_matches(['\n', '\r']);
                if tabs {
                    end = end.trim_start_matches('\t');
                }
                if end == &found[2] {
                    break;
                }
                body.push_str(inner);
            }
            bodies.push((line.to_owned(), body));
        }
    }
    (code, bodies)
}

/// The commands a script runs, without the text it carries.
fn shell_code(script: &str) -> String {
    let (code, _) = heredocs(script);
    QUOTED_OR_COMMENT
        .replace_all(&code, |found: &regex::Captures<'_>| {
            if &found[0] == "\\\n" {
                String::new()
            } else {
                // A comment keeps what stood before it.
                format!("{}''", found.get(1).map_or("", |before| before.as_str()))
            }
        })
        .into_owned()
}

/// How many times the code runs the create command; its name must end the shell word.
fn creates(code: &str) -> usize {
    CREATE
        .find_iter(code)
        .filter(|found| {
            let next = code[found.end()..].chars().next();
            next.is_none_or(|next| next.is_whitespace() || ";&|)".contains(next))
        })
        .count()
}

/// A script split at the command separators that stand outside quotes.
fn segments(script: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let (mut start, mut quote, mut skip) = (0, None, false);
    let bytes = script.as_bytes();
    for (at, &byte) in bytes.iter().enumerate() {
        if skip {
            skip = false;
            continue;
        }
        if let Some(open) = quote {
            skip = byte == b'\\' && open == b'"';
            if byte == open {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'\\' => skip = true,
            // `>|` writes over a file and is no pipe.
            b'>' => skip = bytes.get(at + 1) == Some(&b'|'),
            b';' | b'|' | b'\n' | b'&' => {
                if byte == b'&' && bytes.get(at + 1) != Some(&b'&') && start != at {
                    continue;
                }
                segments.push(&script[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    segments.push(&script[start..]);
    segments
}

/// The owner, the repository and the number that the address of a pull request names.
pub(super) fn pull_request(address: &str) -> Option<(String, String, u64)> {
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        regex(r"^https?://(?:www\.)?github\.com/([\w.-]+)/([\w.-]+)/pull/([0-9]+)(?:[/?#].*)?$")
    });
    let found = PATH.captures(address)?;
    Some((
        found[1].to_owned(),
        found[2].to_owned(),
        found[3].parse().ok()?,
    ))
}

/// The addresses of the pull requests that a command opened: those on lines of their own in the output of a script
/// that runs `gh pr create`. One that the script names elsewhere existed before it ran, and more addresses than create
/// commands means that something else printed some, so none are taken.
fn opened_by(script: &str, output: &str) -> Vec<String> {
    if !script.contains("create") {
        return Vec::new();
    }
    let code = shell_code(script);
    let count = creates(&code);
    let others: Vec<&str> = SEPARATOR
        .split(&code)
        .filter(|part| creates(part) == 0)
        .collect();
    if count == 0 || LISTS.is_match(&others.join("\n")) {
        return Vec::new();
    }
    let (bodyless, bodies) = heredocs(script);
    let mut other: Vec<&str> = segments(&bodyless)
        .into_iter()
        .filter(|segment| creates(&shell_code(segment)) == 0)
        .collect();
    let printed = bodies
        .iter()
        .filter(|(line, _)| creates(&shell_code(line)) == 0);
    other.extend(printed.map(|(_, body)| body.as_str()));
    let other = other.join("\n");
    let mut opened: Vec<String> = Vec::new();
    for found in URL_LINE.captures_iter(output) {
        let address = &found[1];
        let Some((owner, name, number)) = pull_request(address) else {
            continue;
        };
        let named = format!(r#"(?:^|[\s#/=("']){number}(?:$|[\s);&|/"'])"#);
        // Printed as `/pull/12` or `/pull/12/files`, in whatever case, it is one.
        let same = |other: &str| {
            pull_request(other).is_some_and(|(o, r, n)| {
                (o.to_ascii_lowercase(), r.to_ascii_lowercase(), n)
                    == (
                        owner.to_ascii_lowercase(),
                        name.to_ascii_lowercase(),
                        number,
                    )
            })
        };
        let known = opened.iter().any(|address| same(address));
        if !known && !regex(&named).is_match(&other) {
            opened.push(address.to_owned());
        }
    }
    if opened.len() > count {
        return Vec::new();
    }
    opened
}

/// What the calls of these messages opened, in that order. A call that failed still opened what it printed.
pub(super) fn opened(messages: &[Message]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for call in messages
        .iter()
        .filter_map(|message| message.call.as_deref())
    {
        let (Some(script), Some(output)) = (&call.command, &call.output) else {
            continue;
        };
        for address in opened_by(script, output) {
            if !all
                .iter()
                .any(|known| pull_request(known) == pull_request(&address))
            {
                all.push(address);
            }
        }
    }
    all
}

/// The last finished command that may have changed a pull request, so that cards read again.
pub(super) fn last_change(messages: &[Message]) -> Option<&str> {
    messages
        .iter()
        .rev()
        .filter_map(|message| message.call.as_deref())
        .filter(|call| call.output.is_some())
        .find(|call| {
            call.command.as_deref().is_some_and(|script| {
                let code = shell_code(script);
                CHANGES.is_match(&code) || creates(&code) > 0
            })
        })
        .map(|call| call.id.as_str())
}

#[cfg(test)]
mod tests {
    use super::{creates, opened_by, shell_code};

    const URL: &str = "https://github.com/o/r/pull/12";

    #[test]
    fn a_pull_request_is_taken_only_from_the_command_that_opened_it() {
        let printed = format!("Creating pull request\n{URL}\n");
        for script in [
            "gh pr create --fill",
            "cd x && GH_TOKEN=t timeout 60 gh pr create -t a",
            "gh pr create --body \"$(cat <<'EOF'\nSee #12 and \"quotes\"\nEOF\n)\"",
        ] {
            assert_eq!(opened_by(script, &printed), [URL], "{script}");
        }
        for script in [
            "echo \"gh pr create\"",
            "printf x \\; gh pr create",
            "gh pr create#x",
            "gh pr create; gh pr list",
            "gh pr view 12 || gh pr create",
            "true # gh pr create",
            "cat <<EOF\ngh pr create\nEOF",
        ] {
            assert_eq!(
                opened_by(script, &printed),
                Vec::<String>::new(),
                "{script}"
            );
        }
        let two = format!("{URL}\nhttps://github.com/o/r/pull/13\n");
        assert_eq!(opened_by("gh pr create", &two), Vec::<String>::new());
        assert_eq!(creates(&shell_code("gh pr create\ngh pr create")), 2);
    }
}
