//! The chats of Claude Code and Codex that ran in one directory, to be deleted with it, or in workspaces that are gone.
//!
//! Which directory counts as a workspace that is gone is ported from Orca:
//! `src/main/workspaces/cleanup/chat-history/{gone-workspace-folder-groups,deleted-workspace-folders,gone-folder-identity}.ts`
//! at commit 4215ecffe. Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead as _, BufReader, ErrorKind};
use std::path::{Component, Path, PathBuf};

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

/// The places the records of `file` name; absent when it cannot be read.
fn places_of(file: &Path) -> Option<Vec<PathBuf>> {
    let open = fs::File::open(file).ok()?;
    let mut places = Vec::new();
    for line in BufReader::new(open).split(b'\n') {
        let line = line.ok()?;
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        // Claude Code names it on its records, Codex in what a session and each turn start with.
        let place = record["cwd"]
            .as_str()
            .or_else(|| record["payload"]["cwd"].as_str());
        if let Some(place) = place {
            places.push(PathBuf::from(place));
        }
    }
    Some(places)
}

/// The records of the chats of Claude Code and Codex of `roots`, each once, with the agent of each.
fn records(roots: &[Roots]) -> Vec<(&'static str, PathBuf)> {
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
                if seen.insert(real) {
                    found.push((agent, file));
                }
            }
        }
    }
    found
}

/// The chats of `roots` whose places, at least one, `goes` accepts.
fn chats_where(roots: &[Roots], goes: impl Fn(&[PathBuf]) -> bool) -> Vec<ChatWithin> {
    let mut found = Vec::new();
    for (agent, file) in records(roots) {
        if !places_of(&file).is_some_and(|places| !places.is_empty() && goes(&places)) {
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
    found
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
    chats_where(roots, |places| {
        places.iter().all(|place| {
            place.starts_with(directory) && !others.iter().any(|other| place.starts_with(other))
        })
    })
}

/// The workspace that `place` was in and that is gone: a directory directly in one of `parents` which is not there,
/// under this spelling or one that differs in case or in the space around it.
fn gone_workspace(place: &Path, parents: &[PathBuf]) -> Option<PathBuf> {
    parents.iter().find_map(|parent| {
        let Component::Normal(name) = place.strip_prefix(parent).ok()?.components().next()? else {
            return None;
        };
        // A step upward leaves what the name says.
        if place.components().any(|c| c == Component::ParentDir) {
            return None;
        }
        let folder = parent.join(name);
        let missing =
            fs::symlink_metadata(&folder).is_err_and(|error| error.kind() == ErrorKind::NotFound);
        // A parent that cannot be listed, as of a disk that is not mounted, proves nothing.
        let wanted = name.to_string_lossy().trim().to_lowercase();
        let lookalike = fs::read_dir(parent).ok()?.any(|entry| {
            entry.map_or(true, |entry| {
                entry.file_name().to_string_lossy().trim().to_lowercase() == wanted
            })
        });
        (missing && !lookalike).then_some(folder)
    })
}

/// The chats of the agents of `roots` that ran only in one workspace that is gone.
///
/// `parents` are the directories whose children are workspaces; `listed` are the directories that are still listed, which keep what holds them.
#[must_use]
pub fn chats_of_gone_workspaces(
    roots: &[Roots],
    parents: &[PathBuf],
    listed: &[PathBuf],
) -> Vec<ChatWithin> {
    // A parent that is a checkout, or is within one, holds what was never made as a workspace.
    let parents: Vec<PathBuf> = parents
        .iter()
        .filter(|parent| {
            !parent.join(".git").exists() && !listed.iter().any(|l| parent.starts_with(l))
        })
        .cloned()
        .collect();
    chats_where(roots, |places| {
        let Some(folder) = places.first().and_then(|p| gone_workspace(p, &parents)) else {
            return false;
        };
        places.iter().all(|place| place.starts_with(&folder))
            && !listed.iter().any(|l| l.starts_with(&folder))
    })
}

/// What the history of Codex of `roots` takes on disk.
#[must_use]
pub fn codex_history_bytes(roots: &[Roots]) -> u64 {
    let mut seen = BTreeSet::new();
    let mut bytes = 0;
    for roots in roots {
        let mut files = Vec::new();
        transcripts(&roots.codex.join("sessions"), 3, &mut files);
        for (_, file) in files {
            let real = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
            if seen.insert(real) {
                bytes += fs::metadata(&file).map_or(0, |found| found.len());
            }
        }
    }
    bytes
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

    #[test]
    fn only_the_chats_of_workspaces_that_are_gone_are_of_them() {
        let root = std::env::temp_dir().join(format!("orcxide-gone-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let roots = Roots::under(&root);
        let project = roots.claude.join("projects/p");
        let parent = root.join("workspaces/repo");
        fs::create_dir_all(&project).expect("directory");
        fs::create_dir_all(parent.join("here")).expect("directory");
        fs::create_dir_all(parent.join("Cased")).expect("directory");
        let chat = |name: &str, places: &[&Path]| {
            let lines: String = places
                .iter()
                .map(|cwd| {
                    serde_json::json!({"type": "user", "cwd": cwd, "message": {"content": name}})
                        .to_string()
                        + "\n"
                })
                .collect();
            fs::write(project.join(format!("{name}.jsonl")), lines).expect("write");
        };
        chat("gone", &[&parent.join("gone"), &parent.join("gone/src")]);
        chat("here", &[&parent.join("here")]);
        chat("cased", &[&parent.join("cased")]);
        chat("moved", &[&parent.join("gone"), &parent.join("here")]);
        chat("two", &[&parent.join("gone"), &parent.join("other")]);
        chat("elsewhere", &[&root.join("elsewhere/gone")]);
        chat("unmounted", &[&root.join("workspaces/away/gone")]);
        chat("listed", &[&parent.join("listed")]);
        chat("up", &[&parent.join("gone/../here")]);
        let parents = [parent.clone(), root.join("workspaces/away")];
        let listed = [parent.join("listed")];
        let found = |parents: &[PathBuf], listed: &[PathBuf]| -> Vec<String> {
            chats_of_gone_workspaces(std::slice::from_ref(&roots), parents, listed)
                .into_iter()
                .map(|chat| chat.title)
                .collect()
        };
        assert_eq!(found(&parents, &listed), ["gone"]);
        // Within a checkout that is listed, nothing is a workspace.
        assert_eq!(
            found(&parents, &[root.join("workspaces")]),
            Vec::<String>::new()
        );
        fs::create_dir_all(parent.join(".git")).expect("directory");
        assert_eq!(found(&parents, &listed), Vec::<String>::new());
        let _ = fs::remove_dir_all(&root);
    }
}
