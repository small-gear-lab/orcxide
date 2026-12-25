//! The words of tmux that Claude Code speaks to the stand-in.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/shared/agent-launch/startup/claude-agent-teams-tmux-compat.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};

/// The command of a call and what follows it, past the options of tmux itself.
pub fn split_command(words: &[String]) -> Result<(String, &[String]), String> {
    let mut at = 0;
    while let Some(word) = words.get(at) {
        if word == "--" {
            break;
        }
        if !word.starts_with('-') || word == "-" {
            return Ok((word.to_lowercase(), &words[at + 1..]));
        }
        match word.as_str() {
            "-V" | "-v" => return Ok((word.clone(), &[])),
            "-L" | "-S" | "-f" => at += 1,
            _ => {}
        }
        at += 1;
    }
    Err("tmux shim requires a command".to_owned())
}

/// The arguments of a command.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub flags: BTreeSet<char>,
    values: BTreeMap<char, Vec<String>>,
    pub positional: Vec<String>,
}

impl Args {
    /// The last value that was given to `flag`.
    pub fn value(&self, flag: char) -> Option<&str> {
        self.values.get(&flag)?.last().map(String::as_str)
    }

    pub fn all(&self, flag: char) -> &[String] {
        self.values.get(&flag).map_or(&[], Vec::as_slice)
    }
}

/// Read the arguments of a command whose flags `with_value` take a value and `alone` do not. The first word that is
/// none of them ends the flags.
pub fn parse(words: &[String], with_value: &str, alone: &str) -> Args {
    let mut args = Args::default();
    let mut rest = words.iter();
    let mut ended = false;
    while let Some(word) = rest.next() {
        if ended {
            args.positional.push(word.clone());
            continue;
        }
        if word == "--" {
            ended = true;
            continue;
        }
        if !word.starts_with('-') || word == "-" || word.starts_with("--") {
            args.positional.push(word.clone());
            ended = true;
            continue;
        }
        let cluster = &word[1..];
        let mut recognized = false;
        for (at, flag) in cluster.char_indices() {
            if alone.contains(flag) {
                args.flags.insert(flag);
                recognized = true;
                continue;
            }
            if with_value.contains(flag) {
                let attached = &cluster[at + flag.len_utf8()..];
                let value = if attached.is_empty() {
                    rest.next().cloned().unwrap_or_default()
                } else {
                    attached.to_owned()
                };
                args.values.entry(flag).or_default().push(value);
                recognized = true;
            } else {
                recognized = false;
            }
            break;
        }
        if !recognized {
            args.positional.push(word.clone());
        }
    }
    args
}

/// The variables that `-e NAME=VALUE` asks for, without those that keep the stand-in working.
pub fn env_overrides(entries: &[String]) -> Vec<(String, String)> {
    entries
        .iter()
        .filter_map(|entry| entry.split_once('='))
        .filter(|(name, _)| {
            let mut letters = name.chars();
            let upper = name.to_uppercase();
            letters
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && letters.all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !["TMUX", "TMUX_PANE", "PATH"].contains(&upper.as_str())
                && !upper.starts_with("ORCXIDE_AGENT_TEAMS_")
        })
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// `format` with each `#{name}` replaced by what `context` says; `fallback` when nothing is left.
pub fn render(format: Option<&str>, context: &[(&str, String)], fallback: &str) -> String {
    let Some(format) = format.filter(|format| !format.is_empty()) else {
        return fallback.to_owned();
    };
    let mut rendered = format.to_owned();
    for (name, value) in context {
        rendered = rendered.replace(&format!("#{{{name}}}"), value);
    }
    // What is not known here is left out.
    let mut from = 0;
    while let Some(start) = rendered[from..].find("#{").map(|at| from + at) {
        match rendered[start + 2..].find('}') {
            Some(length) if length > 0 => {
                rendered.replace_range(start..start + 3 + length, "");
                from = start;
            }
            _ => from = start + 2,
        }
    }
    let trimmed = rendered.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else if format.contains('\t') {
        rendered.clone()
    } else {
        trimmed.to_owned()
    }
}

/// What `send-keys` types.
pub fn keys_text(words: &[String], literal: bool) -> String {
    if literal {
        return words.concat();
    }
    words
        .iter()
        .map(|word| special_key(word).unwrap_or(word))
        .collect()
}

fn special_key(word: &str) -> Option<&'static str> {
    Some(match word.to_lowercase().as_str() {
        "enter" | "c-m" | "kpenter" => "\r",
        "tab" | "c-i" => "\t",
        "space" => " ",
        "bspace" | "backspace" => "\x7f",
        "escape" | "esc" | "c-[" => "\x1b",
        "c-c" => "\x03",
        "c-d" => "\x04",
        "c-z" => "\x1a",
        "c-l" => "\x0c",
        _ => return None,
    })
}

/// A word for a POSIX shell, quoted when it needs it.
fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=@%+,-".contains(c));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The command of a new pane: one argument is a shell command; several are a program with its arguments, whose
/// boundaries are kept.
pub fn pane_command(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [command] => command.clone(),
        _ => words
            .iter()
            .map(|word| quoted(word))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn calls_of_tmux_are_read() {
        let call = words("-L socket -u Split-Window -h -t %1");
        let (command, rest) = split_command(&call).expect("a command");
        assert_eq!((command.as_str(), rest), ("split-window", &call[4..]));
        assert_eq!(split_command(&words("-V")).expect("version").0, "-V");
        assert!(split_command(&words("-L x")).is_err());

        let args = parse(
            &words("-dhP -t%2 -F #{pane_id} -e A=1 -e B=2 cat -x"),
            "cetFl",
            "Pbdfhv",
        );
        assert_eq!(args.flags, BTreeSet::from(['d', 'h', 'P']));
        assert_eq!(
            (args.value('t'), args.value('F')),
            (Some("%2"), Some("#{pane_id}"))
        );
        assert_eq!(args.all('e'), ["A=1", "B=2"]);
        assert_eq!(args.positional, ["cat", "-x"]);
        assert_eq!(parse(&words("-z a"), "", "").positional, ["-z", "a"]);
    }

    #[test]
    fn what_a_pane_is_given_is_kept_whole() {
        let given = [
            "A=1",
            "TMUX=x",
            "Path=/x",
            "ORCXIDE_AGENT_TEAMS_TOKEN=x",
            "1B=2",
            "C",
        ];
        let given: Vec<String> = given.map(str::to_owned).into();
        assert_eq!(env_overrides(&given), [("A".to_owned(), "1".to_owned())]);
        let context = [
            ("pane_id", "%3".to_owned()),
            ("window_index", "0".to_owned()),
        ];
        let format = Some(" #{window_index}:#{pane_id} #{unknown} ");
        assert_eq!(render(format, &context, "?"), "0:%3");
        assert_eq!(render(Some("#{nothing}"), &context, "%9"), "%9");
        assert_eq!(render(Some("#{pane_id}\t#{x}"), &context, ""), "%3\t");
        assert_eq!(keys_text(&words("ls Space -l Enter"), false), "ls -l\r");
        assert_eq!(keys_text(&words("Enter C-c"), true), "EnterC-c");
        assert_eq!(pane_command(&["cd /a && b".to_owned()]), "cd /a && b");
        let argv = ["claude", "--name", "it's me"].map(str::to_owned);
        assert_eq!(pane_command(&argv), r"claude --name 'it'\''s me'");
    }
}
