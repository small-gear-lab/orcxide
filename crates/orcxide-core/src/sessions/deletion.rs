// Which sessions can be deleted, what goes with one and what is refused follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/ai-vault/contracts/ai-vault-session-deletion.ts
//   src/main/ai-vault/deletion/session-delete-target.ts
//   src/main/ai-vault/deletion/codex-session-delete.ts
//   src/main/ai-vault/deletion/session-delete-command.ts
//   src/main/ai-vault/deletion/opencode-session-delete.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A past session is deleted: its transcript and what only belongs to it, and nothing outside the place where its
//! agent keeps sessions. Codex deletes its own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Roots, Session, databases};

/// The places where `agent` keeps its sessions as files. None for an agent whose sessions are not deleted as files.
fn places(roots: &Roots, agent: &str) -> Vec<PathBuf> {
    match agent {
        "claude" => vec![roots.claude.join("projects")],
        "codex" => vec![roots.codex.join("sessions")],
        "gemini" => vec![roots.gemini.clone()],
        "copilot" => vec![roots.copilot.clone()],
        "cursor" => vec![roots.cursor.join("projects")],
        "devin" => vec![roots.devin.clone()],
        "antigravity" => vec![roots.antigravity.join("brain")],
        "droid" => vec![roots.droid.clone()],
        "pi" => vec![roots.pi.clone()],
        "codebuddy" => vec![roots.codebuddy.clone()],
        "omp" => roots.omp.clone(),
        "openclaw" => roots.openclaw.clone(),
        "rovo" => vec![roots.rovo.clone()],
        "grok" => vec![
            roots.grok.join("sessions"),
            roots.grok.join("agent-host"),
            roots.grok_desktop.join("agent-host-daemon"),
        ],
        "cline" => vec![roots.cline.clone()],
        _ => Vec::new(),
    }
}

/// Why a session cannot be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undeletable {
    /// Its agent keeps no session that could be taken away alone.
    Agent,
    /// This one is not where its agent keeps them.
    Session,
}

/// Why `session` of these places cannot be deleted; none when it can.
#[must_use]
pub fn undeletable(roots: &Roots, session: &Session) -> Option<Undeletable> {
    // A row of a database has no file of its own; OpenCode 2 deletes its own rows.
    let row = databases::split(&session.file).is_some();
    if session.agent == "opencode2" {
        return (!row).then_some(Undeletable::Session);
    }
    let places = places(roots, session.agent);
    if places.is_empty() {
        Some(Undeletable::Agent)
    } else {
        let inside = places.iter().any(|place| session.file.starts_with(place));
        (row || !inside).then_some(Undeletable::Session)
    }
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

/// The programs that delete the sessions of their own stores.
#[derive(Debug, Clone)]
pub struct Deleters {
    pub codex: PathBuf,
    pub opencode: PathBuf,
}

/// Delete `session`. What is a file or a directory is taken away by `remove`, which the desktop gives to its trash.
///
/// # Errors
///
/// Why it is refused, or what could not be deleted.
pub fn delete_session(
    roots: &Roots,
    session: &Session,
    programs: &Deleters,
    remove: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let refused = || "this session cannot be deleted".to_owned();
    if undeletable(roots, session).is_some() {
        return Err(refused());
    }
    if session.agent == "opencode2" {
        let (database, id) = databases::split(&session.file).ok_or_else(refused)?;
        return delete_with_opencode(database, id, &programs.opencode);
    }
    let place = places(roots, session.agent)
        .into_iter()
        .find(|place| session.file.starts_with(place))
        .ok_or_else(refused)?;
    let file = inside(&session.file, &place, false).ok_or_else(refused)?;
    if session.agent == "codex" {
        return delete_with_codex(&roots.codex, &session.id, &programs.codex);
    }
    // What goes with it first, so that a failure leaves the session listed to be tried again.
    match session.agent {
        "claude" => {
            let stem = session.file.file_stem().and_then(|stem| stem.to_str());
            let stem = stem.filter(|stem| *stem != "." && *stem != "..");
            let stem = stem.ok_or_else(refused)?;
            let beside = session.file.with_extension("");
            if let Some(beside) = inside(&beside, &place, true) {
                remove(&beside)?;
            }
            let environments = roots.claude.join("session-env");
            if let Some(environment) = inside(&environments.join(stem), &environments, true) {
                remove(&environment)?;
            }
        }
        // The session owns its directory.
        "rovo" | "cline" => return remove_owner(&session.file, &place, remove),
        "grok"
            if session
                .file
                .file_name()
                .is_some_and(|n| n == "summary.json")
                && place == roots.grok.join("sessions") =>
        {
            return remove_owner(&session.file, &place, remove);
        }
        "antigravity" => return delete_antigravity(roots, session, &place, remove),
        _ => {}
    }
    remove(&file)
}

/// Remove the directory that holds `file`, which must be below `place`.
fn remove_owner(
    file: &Path,
    place: &Path,
    remove: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let owner = file.parent().and_then(|owner| inside(owner, place, true));
    remove(
        &owner
            .ok_or_else(|| crate::words::said("this session has no directory of its own", &[]))?,
    )
}

/// What is kept of a conversation of Antigravity beside its transcript, then the conversation.
fn delete_antigravity(
    roots: &Roots,
    session: &Session,
    place: &Path,
    remove: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let refused = || "this session has no directory of its own".to_owned();
    let conversation = session.file.ancestors().find(|a| a.parent() == Some(place));
    let conversation = conversation.ok_or_else(refused)?;
    let id = conversation.file_name().and_then(|name| name.to_str());
    let id = id.filter(|id| *id == session.id).ok_or_else(refused)?;
    let directory = inside(conversation, place, true).ok_or_else(refused)?;
    for (kept, suffix) in [
        ("conversations", ".db"),
        ("conversations", ".db-wal"),
        ("conversations", ".db-shm"),
        ("conversations", ".db-journal"),
        ("conversations", ".pb"),
        ("conversations", ".meta"),
        ("annotations", ".pbtxt"),
        ("presence", ".lock"),
    ] {
        let beside = roots.antigravity.join(kept).join(format!("{id}{suffix}"));
        if let Some(beside) = inside(&beside, &roots.antigravity, false) {
            remove(&beside)?;
        }
    }
    remove(&directory)
}

/// Run the command with which an agent deletes a session of its own; one that is gone already is deleted.
fn run_deleter(command: &mut Command) -> Result<(), String> {
    let done = command
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let said = [done.stdout, done.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    let gone = [
        "No active or archived session found matching",
        "Session not found",
    ];
    if done.status.success() || gone.iter().any(|words| said.contains(words)) {
        Ok(())
    } else {
        Err(said.trim().chars().take(400).collect())
    }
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
        return Err(crate::words::said("Invalid Codex session ID.", &[]));
    }
    run_deleter(
        Command::new(codex)
            .args(["--no-daemon", "delete", "--force", id])
            .env("CODEX_HOME", home),
    )
}

fn delete_with_opencode(database: &Path, id: &str, opencode: &Path) -> Result<(), String> {
    // It is an argument of a command.
    let fits = id.len() <= 256
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c));
    if !fits {
        return Err(crate::words::said("Invalid OpenCode session ID.", &[]));
    }
    let mut command = Command::new(opencode);
    command.args(["session", "delete", id]);
    let usual = std::env::var_os("HOME")
        .map(|home| Path::new(&home).join(".local/share/opencode/opencode.db"));
    if usual.as_deref() == Some(database) {
        command
            .env_remove("OPENCODE_DB")
            .env_remove("XDG_DATA_HOME");
    } else {
        // Another store is served by no background service that is shared.
        command.arg("--standalone").env("OPENCODE_DB", database);
        if let Some(data) = database.parent().and_then(Path::parent) {
            command.env("XDG_DATA_HOME", data);
        }
    }
    run_deleter(&mut command)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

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
            branch: None,
            model: None,
            empty: false,
        }
    }

    /// A program that can be run at once. A file that this process wrote itself may be "busy" (`ETXTBSY`) while
    /// another test starts a program, so a shell writes it.
    fn write_program(path: &Path, script: &str) {
        let written = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf %s "$2" > "$1" && chmod 755 "$1""#, "sh"])
            .arg(path)
            .arg(script)
            .status();
        assert!(written.is_ok_and(|status| status.success()), "{path:?}");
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
        let stand_in = root.join("codex-stand-in");
        let codex = Deleters {
            codex: stand_in.clone(),
            opencode: root.join("opencode-stand-in"),
        };
        let gone = |path: &Path| {
            let done = if path.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            };
            done.map_err(|error| error.to_string())
        };
        for file in [&outside, &linked, &project.join("../../../outside.jsonl")] {
            let wanted = session("claude", "x", file);
            assert!(
                delete_session(&roots, &wanted, &codex, &gone).is_err(),
                "{file:?}"
            );
        }
        assert!(outside.exists());
        delete_session(&roots, &session("claude", "one", &one), &codex, &gone).expect("deleted");
        assert!(!one.exists() && !project.join("one").exists() && !environment.exists());
        assert!(two.exists());

        let day = roots.codex.join("sessions/2026/01/01");
        fs::create_dir_all(&day).expect("directory");
        let rollout = day.join("rollout.jsonl");
        fs::write(&rollout, "{}").expect("write");
        let script = "#!/bin/sh\necho \"$CODEX_HOME $*\" > \"$CODEX_HOME/asked\"\n";
        write_program(&stand_in, script);
        let id = "0199aaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        delete_session(&roots, &session("codex", id, &rollout), &codex, &gone).expect("deleted");
        let asked = fs::read_to_string(roots.codex.join("asked")).expect("asked");
        assert!(
            asked.ends_with(&format!("--no-daemon delete --force {id}\n")),
            "{asked}"
        );
        assert!(
            delete_session(&roots, &session("codex", "--all", &rollout), &codex, &gone).is_err()
        );
        assert_eq!(
            undeletable(&roots, &session("opencode", "1", &rollout)),
            Some(Undeletable::Agent)
        );

        let script = "#!/bin/sh\necho \"$*\" > \"$0.asked\"\n";
        write_program(&codex.opencode, script);
        let database = roots.opencode.join("opencode.db");
        let row = database.with_extension("db#ses_1");
        delete_session(&roots, &session("opencode2", "ses_1", &row), &codex, &gone)
            .expect("deleted");
        let asked = fs::read_to_string(root.join("opencode-stand-in.asked")).expect("asked");
        assert!(asked.starts_with("session delete ses_1"), "{asked}");

        let cline = roots.cline.join("c1");
        let grok = roots.grok.join("sessions/g/s1");
        let brain = roots.antigravity.join("brain/a1");
        let logs = brain.join(".system_generated/logs");
        let kept = roots.antigravity.join("conversations");
        for directory in [&cline, &grok, &logs, &kept] {
            fs::create_dir_all(directory).expect("directory");
        }
        for (agent, id, file) in [
            ("cline", "c1", cline.join("c1.json")),
            ("grok", "s1", grok.join("summary.json")),
            ("antigravity", "a1", logs.join("transcript.jsonl")),
        ] {
            fs::write(&file, "{}").expect("write");
            fs::write(kept.join("a1.db"), "").expect("write");
            delete_session(&roots, &session(agent, id, &file), &codex, &gone).expect("deleted");
        }
        assert!(!cline.exists() && !grok.exists() && !brain.exists());
        assert!(!kept.join("a1.db").exists() && roots.grok.join("sessions/g").exists());
        // A file at the top names no directory of one session.
        let loose = roots.cline.join("loose.json");
        fs::write(&loose, "{}").expect("write");
        let loose = session("cline", "loose", &loose);
        assert!(delete_session(&roots, &loose, &codex, &gone).is_err());
        assert!(roots.cline.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
