//! The chats of Claude Code and Codex that ran in one directory, to be deleted with it.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{MESSAGES, Roots, codex_history, reading_of, transcripts};

/// One chat that ran in a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatWithin {
    /// Its record.
    pub file: PathBuf,
    /// What it was called, or what was asked first.
    pub title: String,
}

/// Whether every place the records of `file` name is within `directory` and none within `others`, and there is one.
fn ran_within(file: &Path, directory: &Path, others: &[PathBuf]) -> bool {
    let Ok(open) = fs::File::open(file) else {
        return false;
    };
    let mut named = false;
    for line in BufReader::new(open).split(b'\n') {
        let Ok(line) = line else {
            return false;
        };
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        // Claude Code names it on its records, Codex in what a session and each turn start with.
        let place = record["cwd"]
            .as_str()
            .or_else(|| record["payload"]["cwd"].as_str());
        let Some(place) = place.map(Path::new) else {
            continue;
        };
        if !place.starts_with(directory) || others.iter().any(|other| place.starts_with(other)) {
            return false;
        }
        named = true;
    }
    named
}

/// The chats of the agents of `roots` that ran within `directory` and nowhere else. `others` are directories inside
/// it that stay, as a worktree that was made in this one.
#[must_use]
pub fn chats_within(roots: &[Roots], directory: &Path, others: &[PathBuf]) -> Vec<ChatWithin> {
    let others: Vec<PathBuf> = others
        .iter()
        .filter(|other| other.as_path() != directory && other.starts_with(directory))
        .cloned()
        .collect();
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for roots in roots {
        for (agent, under, depth) in [
            ("claude", roots.claude.join("projects"), 1),
            ("codex", roots.codex.join("sessions"), 3),
        ] {
            let mut files = Vec::new();
            transcripts(&under, depth, &mut files);
            let mut files: Vec<PathBuf> = files.into_iter().map(|(_, file)| file).collect();
            files.sort();
            if agent == "codex" {
                codex_history::newest(&mut files);
            }
            for file in files {
                // Accounts may keep their sessions in one place.
                let real = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
                if !seen.insert(real) || !ran_within(&file, directory, &others) {
                    continue;
                }
                let title = reading_of(agent, &file, MESSAGES, false)
                    .and_then(|reading| reading.named.or(reading.first))
                    .unwrap_or_default();
                let title = title
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(80)
                    .collect();
                found.push(ChatWithin { file, title });
            }
        }
    }
    found
}

/// Delete the record of a chat, and what Claude Code keeps beside it in a directory of its name.
///
/// # Errors
///
/// Why the record or the directory cannot be deleted.
pub fn delete_chat(chat: &ChatWithin) -> std::io::Result<()> {
    // What a thread of Codex continues goes with it.
    codex_history::remove_older(&chat.file)?;
    fs::remove_file(&chat.file)?;
    let beside = chat.file.with_extension("");
    // A link is left: what it points at is not of this chat.
    if fs::symlink_metadata(&beside).is_ok_and(|m| m.is_dir()) {
        fs::remove_dir_all(beside)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chats_that_stayed_in_the_directory_go_with_it() {
        let root = std::env::temp_dir().join(format!("orcxide-within-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let roots = Roots::under(&root);
        let project = roots.claude.join("projects/p");
        let day = roots.codex.join("sessions/2026/12/25");
        fs::create_dir_all(project.join("inside/subagents")).expect("directory");
        fs::create_dir_all(&day).expect("directory");
        let claude = |cwd: &str, text: &str| {
            format!(
                "{{\"type\":\"user\",\"cwd\":\"{cwd}\",\"message\":{{\"content\":\"{text}\"}}}}\n"
            )
        };
        fs::write(project.join("inside.jsonl"), claude("/w/a/src", "fix it")).expect("write");
        fs::write(project.join("beside.jsonl"), claude("/w/ab", "other")).expect("write");
        fs::write(
            project.join("moved.jsonl"),
            claude("/w/a", "here") + &claude("/w", "there"),
        )
        .expect("write");
        fs::write(project.join("nested.jsonl"), claude("/w/a/kept", "kept")).expect("write");
        fs::write(project.join("placeless.jsonl"), "{\"type\":\"summary\"}\n").expect("write");
        fs::write(
            day.join("rollout-x.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"x\",\"cwd\":\"/w/a\"}}\n",
        )
        .expect("write");
        let found = chats_within(
            &[roots.clone(), roots],
            Path::new("/w/a"),
            &[PathBuf::from("/w/a/kept"), PathBuf::from("/w")],
        );
        let names: Vec<_> = found
            .iter()
            .filter_map(|chat| chat.file.file_name()?.to_str())
            .collect();
        assert_eq!(names, ["inside.jsonl", "rollout-x.jsonl"]);
        assert_eq!(found[0].title, "fix it");
        for chat in &found {
            delete_chat(chat).expect("deleted");
        }
        assert!(!project.join("inside.jsonl").exists() && !project.join("inside").exists());
        assert!(project.join("moved.jsonl").exists() && project.join("beside.jsonl").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
