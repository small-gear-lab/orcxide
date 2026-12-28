// Cloning and creating a repository follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/git/repositories/cloning/repo-clone-path.ts
//   src/main/git/repositories/cloning/staged-clone-target.ts
//   src/main/ipc/repos/repo-creation-handlers.ts
//   src/shared/git/remotes/git-clone-failure-message.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A repository that is not there yet: cloned from a URL, or new.

use std::fs;
use std::io::{self, Read as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};

use crate::git::{self, Error};

/// Tells apart the clones that one process makes at a time.
static CLONES: AtomicU64 = AtomicU64::new(0);

/// How much of what `git clone` says is kept: its reason is at the end.
const SAID: usize = 4096;

const fn invalid(reason: String) -> Error {
    Error::Invalid(reason)
}

/// A name that is one directory inside another one.
fn folder_name(name: &str) -> Result<&str, Error> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(invalid(crate::words::said(
            "{} is not a folder name",
            &[&format!("{name:?}")],
        )));
    }
    Ok(name)
}

/// The folder a clone of `url` goes into when none is named: the last part of its path, without `.git`.
///
/// # Errors
///
/// When the URL ends in nothing that can name a folder.
pub fn folder_of_url(url: &str) -> Result<String, Error> {
    let source = url.trim().trim_end_matches('/');
    let source = source.strip_suffix(".git").unwrap_or(source);
    let source = source.trim_end_matches('/');
    // `host:path`, as `ssh` takes it.
    let path = match source.split_once(':') {
        Some((host, path)) if !host.contains('/') && !path.starts_with("//") => path,
        _ => source,
    };
    folder_name(path.rsplit('/').next().unwrap_or_default()).map(ToOwned::to_owned)
}

/// The directory in which something is to be made, made itself when it is not there.
fn made_parent(parent: &Path) -> Result<(), Error> {
    if !parent.is_absolute() {
        return Err(invalid(crate::words::said(
            "{} is not an absolute path",
            &[&parent.display().to_string()],
        )));
    }
    fs::create_dir_all(parent)?;
    Ok(())
}

/// Nothing is there, or an empty directory: what is there is never written over.
fn free(target: &Path) -> Result<bool, Error> {
    let found = match fs::symlink_metadata(target) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error.into()),
    };
    if found.is_dir() && fs::read_dir(target)?.next().is_none() {
        return Ok(false);
    }
    Err(invalid(crate::words::said(
        "{} exists and is not an empty directory",
        &[&target.display().to_string()],
    )))
}

/// How far a clone is, as `git` says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneProgress {
    pub phase: String,
    pub percent: u8,
}

/// Where the latest progress of a clone is left for whoever shows it.
pub type Progress = Arc<Mutex<Option<CloneProgress>>>;

/// `Receiving objects:  45% (9/20)`, also when the server says it.
fn progress_of(line: &str) -> Option<CloneProgress> {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (phase, rest) = line.split_once(':')?;
    let worded = |c: char| c.is_alphanumeric() || c == '_' || c.is_whitespace();
    if phase.is_empty() || !phase.chars().all(worded) {
        return None;
    }
    let (percent, _) = rest.trim_start().split_once('%')?;
    Some(CloneProgress {
        phase: phase.trim().to_owned(),
        percent: percent.parse().ok().filter(|percent| *percent <= 100)?,
    })
}

/// Clone `url` into a directory of `parent`, and say where. Setting `cancel` stops it.
///
/// The clone is made beside its place and moved there when it is complete, so that one that fails leaves nothing.
/// Nobody is there to answer a question, of `git` or of `ssh`.
///
/// # Errors
///
/// When the URL or the name cannot be used, the place is taken, `git` refuses, or it was stopped.
pub fn clone_repository(
    url: &str,
    parent: &Path,
    name: Option<&str>,
    cancel: &AtomicBool,
) -> Result<PathBuf, Error> {
    clone_repository_asking(url, parent, name, cancel, &[], &Progress::default())
}

/// [`clone_repository`] where someone watches: `ask` are the variables that make `ssh` ask them what it asks, and
/// `progress` is where how far the clone is can be read.
///
/// # Errors
///
/// As [`clone_repository`].
pub fn clone_repository_asking(
    url: &str,
    parent: &Path,
    name: Option<&str>,
    cancel: &AtomicBool,
    ask: &[(&str, String)],
    progress: &Progress,
) -> Result<PathBuf, Error> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') || url.chars().any(char::is_control) {
        return Err(invalid(crate::words::said(
            "{} is not a URL of a repository",
            &[&format!("{url:?}")],
        )));
    }
    let name = match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => folder_name(name)?.to_owned(),
        None => folder_of_url(url)?,
    };
    made_parent(parent)?;
    let target = parent.join(name);
    free(&target)?;

    let number = CLONES.fetch_add(1, Ordering::Relaxed);
    let staging = parent.join(format!(".orcxide-clone-{}-{number}", std::process::id()));
    fs::create_dir(&staging)?;
    let done = run_clone(url, parent, &staging, cancel, ask, progress).and_then(|()| {
        // Fails when something came there meanwhile, unless that is an empty directory.
        fs::rename(&staging, &target).map_err(Error::from)
    });
    if let Err(error) = done {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    Ok(target)
}

fn run_clone(
    url: &str,
    parent: &Path,
    into: &Path,
    cancel: &AtomicBool,
    ask: &[(&str, String)],
    progress: &Progress,
) -> Result<(), Error> {
    let mut command = git::command(parent);
    command
        // `--`: the URL is never an option.
        // `--progress`: said also where nothing is a terminal.
        .args(["clone", "--progress", "--"])
        .arg(url)
        .arg(into)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        // With what it starts, so that all of it can be stopped.
        .process_group(0);
    // `ssh` would ask on the terminal this was started from. A command of the user for it is left as it is.
    let chosen = ["GIT_SSH_COMMAND", "GIT_SSH"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
        // A clone takes nothing from the repository it may be run in.
        || ["--global", "--system"]
            .iter()
            .any(|of| git::run(parent, &["config", of, "--get", "core.sshCommand"]).is_ok());
    if !ask.is_empty() {
        command.envs(ask.iter().map(|(name, value)| (name, value)));
    } else if !chosen {
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let mut child = command.spawn()?;
    let progress = Arc::clone(progress);
    let said = child.stderr.take().map(|mut errors| {
        thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buffer = [0; 1024];
            let mut line = Vec::new();
            while let Ok(read @ 1..) = errors.read(&mut buffer) {
                for &byte in &buffer[..read] {
                    if byte != b'\r' && byte != b'\n' {
                        line.push(byte);
                        continue;
                    }
                    if let Some(now) = progress_of(&String::from_utf8_lossy(&line))
                        && let Ok(mut latest) = progress.lock()
                    {
                        *latest = Some(now);
                    }
                    line.clear();
                }
                line.truncate(SAID);
                kept.extend_from_slice(&buffer[..read]);
                kept.drain(..kept.len().saturating_sub(SAID));
            }
            String::from_utf8_lossy(&kept).into_owned()
        })
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child);
            return Err(invalid(crate::words::said("the clone was stopped", &[])));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        thread::sleep(Duration::from_millis(50));
    };
    if status.success() {
        return Ok(());
    }
    let said = said
        .and_then(|thread| thread.join().ok())
        .unwrap_or_default();
    Err(Error::Git(clone_failure(&said)))
}

/// End a process with all of its group.
fn stop(child: &mut Child) {
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    let _ = child.wait();
}

/// The line of what `git clone` said that tells why, without a password that was in the URL.
fn clone_failure(said: &str) -> String {
    let lines = || said.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    let line = lines()
        .find_map(|line| {
            let at = line.find("fatal:").or_else(|| line.find("error:"))?;
            Some(&line[at..])
        })
        .or_else(|| lines().next())
        .unwrap_or("unknown error");
    let mut reason = without_credentials(line);
    let said = said.to_lowercase();
    if said.contains("host key verification failed") {
        reason.push_str(" (connect once with ssh from a terminal to trust the key of this host)");
    } else if said.contains("publickey") {
        reason.push_str(" (ssh cannot ask for a passphrase here: load the key with ssh-add)");
    }
    reason
}

/// `https://***@host/…` for a URL that names a user.
fn without_credentials(line: &str) -> String {
    let words = line.split(' ').map(|word| {
        let Some((scheme, rest)) = word.split_once("://") else {
            return word.to_owned();
        };
        let host_end = rest.find('/').unwrap_or(rest.len());
        rest[..host_end].rfind('@').map_or_else(
            || word.to_owned(),
            |at| format!("{scheme}://***{}", &rest[at..]),
        )
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Make a new repository `name` in `parent`, with an empty first commit, which worktrees need; and say where.
///
/// # Errors
///
/// When the name cannot be used, the place is taken, or `git` refuses. What this made is then removed.
pub fn create_repository(parent: &Path, name: &str) -> Result<PathBuf, Error> {
    let name = folder_name(name.trim())?;
    made_parent(parent)?;
    let target = parent.join(name);
    let made = free(&target)?;
    if made {
        fs::create_dir(&target)?;
    }
    let started = git::run(&target, &["init", "--quiet"]).and_then(|_| {
        git::run(
            &target,
            &["commit", "--quiet", "--allow-empty", "-m", "Initial commit"],
        )
    });
    let Err(error) = started else {
        return Ok(target);
    };
    // Only what was made here: the directory was empty.
    let _ = fs::remove_dir_all(if made { target } else { target.join(".git") });
    let said = error.to_string();
    if said.contains("user.name") || said.contains("user.email") {
        return Err(invalid(crate::words::said(
            "git does not know who you are: set user.name and user.email with `git config --global`",
            &[],
        )));
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::process::Command;
    use std::time::Instant;

    use super::*;

    #[test]
    fn the_folder_of_a_clone_comes_from_the_url() {
        for (url, folder) in [
            ("https://example.invalid/a/tool.git", "tool"),
            ("git@example.invalid:tool.git", "tool"),
            ("ssh://git@example.invalid:22/a/tool/", "tool"),
            ("/srv/git/tool.git/", "tool"),
            ("../tool", "tool"),
        ] {
            assert_eq!(folder_of_url(url).expect(url), folder, "{url}");
        }
        for url in ["", "https://example.invalid/a/..", ".", "host:"] {
            assert!(folder_of_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn stopping_ends_what_the_process_started_too() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & echo $!; wait"])
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("sh");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the number of sleep");
        let helper = format!("/proc/{}/stat", line.trim());
        stop(&mut child);
        // Gone, or ended and not yet waited for.
        let runs = || fs::read_to_string(&helper).is_ok_and(|stat| !stat.contains(") Z "));
        let deadline = Instant::now() + Duration::from_secs(5);
        while runs() {
            assert!(Instant::now() < deadline, "sleep still runs");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_failed_clone_says_why_without_the_password() {
        let said = "Cloning into 'x'...\nfatal: unable to access 'https://me:secret@example.invalid/x/': no\n";
        assert_eq!(
            clone_failure(said),
            "fatal: unable to access 'https://***@example.invalid/x/': no"
        );
        assert!(clone_failure("git@h: Permission denied (publickey).\n").contains("ssh-add"));
    }
}
