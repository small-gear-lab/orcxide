// The history and settings that an account shares with the agent's usual folder follow Orca
// (https://github.com/stablyai/orca), commit 2f0351315a94:
//   src/main/claude-accounts/profiles/setup/claude-profile-history.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-prompt-history.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-provisioning.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-sharing.ts
//   src/main/filesystem/merged-directory-link.ts
//   src/main/codex/history/shared-store/codex-account-history-links.ts
//   src/main/codex/history/shared-store/codex-account-history-fastpath.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An account that orcxide made shares the history and the settings of the agent's usual folder, `~/.claude` and
//! `~/.codex`: its history folders are links to theirs, and their settings are copied to it. Unlike Orca, nothing
//! that holds something is moved or deleted to make room for a link: an account that has history of its own keeps
//! it to itself.

mod settings;
#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::cli::accounts::ours;
use crate::config::Account;

/// The folders of Claude Code whose history the accounts share.
const CLAUDE_HISTORY: [&str; 9] = [
    "projects",
    "session-env",
    "file-history",
    "shell-snapshots",
    "todos",
    "paste-cache",
    "tasks",
    "plans",
    "transcripts",
];
/// The prompts typed before, which the accounts share too.
const PROMPTS: &str = "history.jsonl";

/// Codex locks a thread in this folder, so it is shared before any history is.
const LOCKS: &str = "thread-writer-locks";
const CODEX_HISTORY: [&str; 2] = ["sessions", "archived_sessions"];
const CODEX_STORE: [&str; 3] = ["sessions", "archived_sessions", "rollout-migrations"];
/// What stays in each account of Codex: logs, sockets, secrets, and what is shared in its own way.
const CODEX_PRIVATE: [&str; 17] = [
    "log",
    "tmp",
    "app-server-control",
    "app-server-daemon",
    "ipc",
    "secrets",
    "skills",
    "hooks",
    "plugins",
    "plugin-state",
    "profile-v2",
    "themes",
    "prompts",
    "rules",
    "memories",
    "memories_extensions",
    LOCKS,
];

/// The usual folders of the agents, which the accounts share with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemHomes {
    pub claude: PathBuf,
    /// The `.claude.json` of that folder.
    pub claude_state: PathBuf,
    /// Whether `claude` is `~/.claude`, whose memory an account imports rather than copies.
    pub usual_claude: bool,
    pub codex: PathBuf,
    /// `CODEX_SQLITE_HOME` is set, which places the databases of every account by itself.
    pub sqlite_set: bool,
}

impl SystemHomes {
    /// Those of the environment of this process; none in tests, which give their own.
    #[must_use]
    pub fn of_user() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let set = |name| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let home = set("HOME")?;
        let claude = set("CLAUDE_CONFIG_DIR");
        Some(Self {
            claude_state: claude.as_ref().unwrap_or(&home).join(".claude.json"),
            usual_claude: claude.is_none(),
            claude: claude.unwrap_or_else(|| home.join(".claude")),
            codex: set("CODEX_HOME").unwrap_or_else(|| home.join(".codex")),
            sqlite_set: set("CODEX_SQLITE_HOME").is_some(),
        })
    }

    fn of(&self, agent: &str) -> Option<&Path> {
        match agent {
            "claude" => Some(&self.claude),
            "codex" => Some(&self.codex),
            _ => None,
        }
    }
}

/// Where the accounts are, and what they share with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sharing {
    /// The folder in which orcxide makes accounts.
    pub accounts: PathBuf,
    pub system: SystemHomes,
}

impl Sharing {
    #[must_use]
    pub fn of_user() -> Option<Self> {
        Some(Self {
            accounts: crate::launch::accounts_of_user()?,
            system: SystemHomes::of_user()?,
        })
    }

    /// The usual folder of the agent of an account that may share with it: one orcxide made, that is a folder of
    /// its own, apart from the usual one. A folder of the user's is left as it is.
    fn system_of(&self, account: &Account) -> Option<&Path> {
        let system = self.system.of(&account.agent)?;
        let own = &account.directory;
        let folder = own.symlink_metadata().is_ok_and(|found| found.is_dir());
        if !folder || !ours(Some(&self.accounts), account) {
            return None;
        }
        let own = fs::canonicalize(own).ok()?;
        let system_is = fs::canonicalize(system).unwrap_or_else(|_| system.to_owned());
        (!own.starts_with(&system_is) && !system_is.starts_with(&own)).then_some(system)
    }

    /// Where the sharing keeps what it copied last, beside the accounts and apart from them.
    fn records(&self, account: &Account) -> Option<PathBuf> {
        let name = account.directory.file_name()?;
        Some(
            self.accounts
                .join(&account.agent)
                .join(".shared")
                .join(name),
        )
    }

    /// Whether the history of the account is that of the usual folder.
    #[must_use]
    pub fn shares_history(&self, account: &Account) -> bool {
        let names: &[&str] = match account.agent.as_str() {
            "claude" => &CLAUDE_HISTORY[..1],
            _ => &CODEX_HISTORY,
        };
        self.system_of(account).is_some_and(|system| {
            names
                .iter()
                .all(|name| same(&account.directory.join(name), &system.join(name)))
        })
    }

    /// Whether the account holds history of its own, which is not shared.
    #[must_use]
    pub fn keeps_own_history(&self, account: &Account) -> bool {
        let names: Vec<&str> = match account.agent.as_str() {
            "claude" => CLAUDE_HISTORY[..1]
                .iter()
                .copied()
                .chain([PROMPTS])
                .collect(),
            _ => CODEX_HISTORY.to_vec(),
        };
        self.system_of(account).is_some_and(|system| {
            names.iter().any(|name| {
                let own = account.directory.join(name);
                !holds_nothing(&own) && !same(&own, &system.join(name))
            })
        })
    }

    /// Bring the account up to what it shares with the usual folder. Says what could not be done.
    pub fn prepare(&self, account: &Account, share_codex_history: bool) -> Vec<String> {
        // One at a time: a window starts it aside while a launch runs it.
        static BUSY: Mutex<()> = Mutex::new(());
        let _busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(system) = self.system_of(account) else {
            return Vec::new();
        };
        let Some(records) = self.records(account) else {
            return Vec::new();
        };
        let mut warnings = Vec::new();
        if let Err(error) = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&records)
        {
            return vec![format!("{}: {error}", records.display())];
        }
        let own = &account.directory;
        if account.agent == "claude" {
            claude_history(own, system, &mut warnings);
            settings::claude(own, &self.system, &records, &mut warnings);
        } else {
            settings::codex(own, system, &records, &mut warnings);
            let shared = share_codex_history && codex_history(own, system, &mut warnings);
            if !share_codex_history {
                unshare_codex(own, system, &mut warnings);
            }
            // The databases of an account that has its own stay its own.
            let databases = shared && !self.system.sqlite_set && !has_databases(own);
            settings::sqlite_home(own, system, databases, &mut warnings);
        }
        warnings
    }
}

/// Whether both lead to the same place.
fn same(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Whether a link may take the place of `path` with nothing lost: it is not there, an empty folder or an empty file.
fn holds_nothing(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(found) if found.is_dir() => {
            fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
        }
        Ok(found) => found.is_file() && found.len() == 0,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Make `own` a link to `shared`, which is there. One that holds something, or leads elsewhere, stays.
fn link(own: &Path, shared: &Path) -> io::Result<()> {
    match own.symlink_metadata() {
        Ok(found) if found.is_symlink() => return Ok(()),
        // Fails when something is in it.
        Ok(found) if found.is_dir() => match fs::remove_dir(own) {
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => return Ok(()),
            removed => removed?,
        },
        Ok(found) if found.len() == 0 => fs::remove_file(own)?,
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    symlink(shared, own)
}

fn warn(warnings: &mut Vec<String>, path: &Path, done: io::Result<()>) {
    if let Err(error) = done {
        warnings.push(format!("{}: {error}", path.display()));
    }
}

/// Make the shared folder when it is not there, then link to it, unless it leads back into the account.
fn share_folder(own: &Path, system: &Path, name: &str, warnings: &mut Vec<String>) {
    let shared = system.join(name);
    let made = fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&shared)
        .and_then(|()| {
            let back = fs::canonicalize(&shared)?.starts_with(fs::canonicalize(own)?);
            if back {
                Ok(())
            } else {
                link(&own.join(name), &shared)
            }
        });
    warn(warnings, &own.join(name), made);
}

fn claude_history(own: &Path, system: &Path, warnings: &mut Vec<String>) {
    for name in CLAUDE_HISTORY {
        share_folder(own, system, name, warnings);
    }
    let shared = system.join(PROMPTS);
    // Made only when it is not there: Claude Code may be writing into it.
    let made = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&shared);
    let there = match made {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => link(&own.join(PROMPTS), &shared),
    };
    warn(warnings, &own.join(PROMPTS), there);
}

/// Link the history of a Codex account. Says whether its sessions are now those of the usual folder.
fn codex_history(own: &Path, system: &Path, warnings: &mut Vec<String>) -> bool {
    // Codex moves a rollout from one history folder to the other when it archives: both or neither.
    let free = |name: &&str| {
        let path = own.join(name);
        holds_nothing(&path) || same(&path, &system.join(name))
    };
    if !CODEX_HISTORY.iter().chain([&LOCKS]).all(free) {
        return false;
    }
    share_folder(own, system, LOCKS, warnings);
    if !same(&own.join(LOCKS), &system.join(LOCKS)) {
        return false;
    }
    let mut names: Vec<String> = CODEX_STORE.iter().map(ToString::to_string).collect();
    for home in [system, own] {
        let folders = fs::read_dir(home)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
        for entry in folders {
            let name = entry.file_name().to_string_lossy().into_owned();
            let private = name.starts_with('.') || CODEX_PRIVATE.contains(&name.as_str());
            if !private && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    for name in &names {
        share_folder(own, system, name, warnings);
    }
    CODEX_HISTORY
        .iter()
        .all(|name| same(&own.join(name), &system.join(name)))
}

/// Sharing turned off: later conversations stay in the account. The links become empty folders, and what is
/// shared already stays in the usual folder. The lock folder stays shared, for a Codex that is running.
fn unshare_codex(own: &Path, system: &Path, warnings: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(own) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let kept = name == OsStr::new(LOCKS)
            || name
                .to_str()
                .is_none_or(|name| CODEX_PRIVATE.contains(&name));
        // Only a link that the sharing made: to the folder of the same name.
        let made = entry.file_type().is_ok_and(|kind| kind.is_symlink())
            && fs::read_link(&path).is_ok_and(|to| to == system.join(&name));
        if !kept && made {
            let done = fs::remove_file(&path)
                .and_then(|()| fs::DirBuilder::new().mode(0o700).create(&path));
            warn(warnings, &path, done);
        }
    }
}

fn has_databases(home: &Path) -> bool {
    fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with("state_") && name.ends_with(".sqlite")
        })
}
