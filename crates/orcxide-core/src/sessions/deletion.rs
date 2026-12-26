// Which sessions can be deleted, what goes with one and what is refused follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/ai-vault/contracts/ai-vault-session-deletion.ts
//   src/main/ai-vault/deletion/session-delete-target.ts
//   src/main/ai-vault/deletion/codex-session-delete.ts
//   src/main/ai-vault/deletion/session-delete-command.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A past session is deleted: its transcript and what only belongs to it, and nothing outside the place where its
//! agent keeps sessions. Codex deletes its own.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Roots, Session};

/// The places where `agent` keeps sessions of one file each. None for an agent whose sessions are not deleted here.
fn places(roots: &Roots, agent: &str) -> Vec<PathBuf> {
    match agent {
        "claude" => vec![roots.claude.join("projects")],
        "codex" => vec![roots.codex.join("sessions")],
        "gemini" => vec![roots.gemini.clone()],
        "copilot" => vec![roots.copilot.clone()],
        "droid" => vec![roots.droid.clone()],
        "pi" => vec![roots.pi.clone()],
        "codebuddy" => vec![roots.codebuddy.clone()],
        "omp" => roots.omp.clone(),
        "openclaw" => roots.openclaw.clone(),
        _ => Vec::new(),
    }
}

/// Whether `session` of these places can be deleted.
#[must_use]
pub fn session_is_deletable(roots: &Roots, session: &Session) -> bool {
    // A row of a database has no file of its own.
    !session.file.to_string_lossy().contains('#')
        && places(roots, session.agent)
            .iter()
            .any(|place| session.file.starts_with(place))
}

/// `path`, when it is what it is taken for and really inside `place`: a link is not followed to somewhere else.
fn inside(path: &Path, place: &Path, directory: bool) -> Option<PathBuf> {
    let kind = fs::symlink_metadata(path).ok()?.file_type();
    let fits = if directory {
        kind.is_dir()
    } else {
        kind.is_file()
    };
    let real = fs::canonicalize(path).ok()?;
    let place = fs::canonicalize(place).ok()?;
    (fits && real != place && real.starts_with(place)).then_some(real)
}

/// Delete `session`. `codex` is the program of Codex, which deletes its own.
///
/// # Errors
///
/// Why it is refused, or what could not be deleted.
pub fn delete_session(roots: &Roots, session: &Session, codex: &Path) -> Result<(), String> {
    let refused = || "this session cannot be deleted".to_owned();
    if !session_is_deletable(roots, session) {
        return Err(refused());
    }
    let place = places(roots, session.agent)
        .into_iter()
        .find(|place| session.file.starts_with(place))
        .ok_or_else(refused)?;
    let file = inside(&session.file, &place, false).ok_or_else(refused)?;
    if session.agent == "codex" {
        return delete_with_codex(&roots.codex, &session.id, codex);
    }
    let failed = |error: io::Error| error.to_string();
    // What goes with it first, so that a failure leaves the session listed to be tried again.
    if session.agent == "claude" {
        let stem = session.file.file_stem().and_then(|stem| stem.to_str());
        let stem = stem.filter(|stem| *stem != "." && *stem != "..");
        let stem = stem.ok_or_else(refused)?;
        let beside = session.file.with_extension("");
        if let Some(beside) = inside(&beside, &place, true) {
            fs::remove_dir_all(beside).map_err(failed)?;
        }
        let environments = roots.claude.join("session-env");
        if let Some(environment) = inside(&environments.join(stem), &environments, true) {
            fs::remove_dir_all(environment).map_err(failed)?;
        }
    }
    fs::remove_file(file).map_err(failed)
}

fn delete_with_codex(home: &Path, id: &str, codex: &Path) -> Result<(), String> {
    // It is an argument of a command.
    let uuid = id.len() == 36
        && id.chars().enumerate().all(|(at, c)| {
            if matches!(at, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    if !uuid {
        return Err("Invalid Codex session ID.".to_owned());
    }
    let done = Command::new(codex)
        .args(["delete", "--force", id])
        .env("CODEX_HOME", home)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let said = String::from_utf8_lossy(&done.stderr);
    // One that is gone already is deleted.
    if done.status.success() || said.contains("not found") {
        Ok(())
    } else {
        Err(said.trim().chars().take(400).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn session(agent: &'static str, id: &str, file: &Path) -> Session {
        Session {
            agent,
            id: id.to_owned(),
            directory: None,
            title: "t".to_owned(),
            modified: 0,
            created: 0,
            file: file.to_owned(),
            text: String::new(),
            preview: String::new(),
        }
    }

    #[test]
    fn a_session_goes_with_what_is_its_own_and_nothing_else_does() {
        let root = std::env::temp_dir().join(format!("orcxide-deletion-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let roots = Roots::under(&root);
        let project = roots.claude.join("projects/p");
        let beside = project.join("one/subagents");
        let environment = roots.claude.join("session-env/one");
        for directory in [&beside, &environment] {
            fs::create_dir_all(directory).expect("directory");
        }
        let (one, two) = (project.join("one.jsonl"), project.join("two.jsonl"));
        let outside = root.join("outside.jsonl");
        for file in [&one, &two, &outside] {
            fs::write(file, "{}").expect("write");
        }
        let linked = project.join("linked.jsonl");
        symlink(&outside, &linked).expect("link");
        let codex = root.join("codex-stand-in");
        for file in [&outside, &linked, &project.join("../../../outside.jsonl")] {
            let wanted = session("claude", "x", file);
            assert!(delete_session(&roots, &wanted, &codex).is_err(), "{file:?}");
        }
        assert!(outside.exists());
        delete_session(&roots, &session("claude", "one", &one), &codex).expect("deleted");
        assert!(!one.exists() && !project.join("one").exists() && !environment.exists());
        assert!(two.exists());

        let day = roots.codex.join("sessions/2026/01/01");
        fs::create_dir_all(&day).expect("directory");
        let rollout = day.join("rollout.jsonl");
        fs::write(&rollout, "{}").expect("write");
        let script = "#!/bin/sh\necho \"$CODEX_HOME $*\" > \"$CODEX_HOME/asked\"\n";
        fs::write(&codex, script).expect("write");
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).expect("mode");
        let id = "0199aaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        delete_session(&roots, &session("codex", id, &rollout), &codex).expect("deleted");
        let asked = fs::read_to_string(roots.codex.join("asked")).expect("asked");
        assert!(
            asked.ends_with(&format!("delete --force {id}\n")),
            "{asked}"
        );
        assert!(delete_session(&roots, &session("codex", "--all", &rollout), &codex).is_err());
        assert!(!session_is_deletable(
            &roots,
            &session("opencode", "1", &rollout)
        ));
        let _ = fs::remove_dir_all(&root);
    }
}
