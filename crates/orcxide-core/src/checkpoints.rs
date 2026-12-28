// Keeping the files of a workspace as a commit of its own before a turn, to put them back when the chat is rewound,
// is ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/native-chat/checkpoints/rewind-checkpoint-service.ts
//   src/main/native-chat/checkpoints/rewind-checkpoint-capture-transaction.ts
//   src/main/native-chat/checkpoints/git-checkpoint-capture.ts
//   src/main/native-chat/checkpoints/git-checkpoint-restore.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Snapshots of the files of a Git worktree.
//!
//! A snapshot is a commit under `refs/orcxide/rewind/`, made with an index of its own, so neither the index nor a branch of the user is touched. Ignored files are neither kept nor put back.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Where the snapshots are kept, and where what a restore replaced is.
const SNAPSHOTS: &str = "refs/orcxide/rewind";
const BACKUPS: &str = "refs/orcxide/rewind-backup";
/// How many of each are kept in a repository.
const KEPT: usize = 100;
/// A message waits no longer for its snapshot.
pub const CAPTURE_MOST: Duration = Duration::from_secs(5);
const RESTORE_MOST: Duration = Duration::from_secs(120);

/// Why the files cannot be put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotGit,
    NoSnapshot,
    /// Git holds the index of the workspace.
    IndexLocked,
    Failed(String),
}

impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The file did not exist, and is removed.
    Delete,
    /// The file is gone, and is made again.
    Create,
    /// Its content is replaced.
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: Kind,
}

/// What a restore would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub root: PathBuf,
    /// The snapshot.
    pub commit: String,
    pub changes: Vec<Change>,
}

/// How a restore ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restored {
    /// What was there before is kept in this ref.
    Done(String),
    /// Some files could not be put back; what was there before is kept in this ref.
    Partly { backup: String, why: String },
}

fn wait(mut child: Child, most: Duration) -> Result<Vec<u8>, Refusal> {
    let started = Instant::now();
    let read = |pipe: Option<Box<dyn io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut said = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = io::Read::read_to_end(&mut pipe, &mut said);
            }
            said
        })
    };
    let output = read(child.stdout.take().map(|p| Box::new(p) as _));
    let errors = read(child.stderr.take().map(|p| Box::new(p) as _));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > most {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Refusal::Failed("git did not finish in time".to_owned()));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let output = output.join().unwrap_or_default();
    if status.success() {
        return Ok(output);
    }
    let errors = errors.join().unwrap_or_default();
    Err(Refusal::Failed(
        String::from_utf8_lossy(&errors).trim().to_owned(),
    ))
}

/// Run `git` in `root`, with `index` in place of the one of the workspace, giving it `input`.
fn git(
    root: &Path,
    index: Option<&Path>,
    arguments: &[&str],
    input: &[u8],
    most: Duration,
) -> Result<Vec<u8>, Refusal> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(arguments)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env("GIT_AUTHOR_NAME", "orcxide")
        .env("GIT_AUTHOR_EMAIL", "orcxide@localhost")
        .env("GIT_COMMITTER_NAME", "orcxide")
        .env("GIT_COMMITTER_EMAIL", "orcxide@localhost")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let mut child = command.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input)?;
    }
    wait(child, most)
}

fn line(said: &[u8]) -> String {
    String::from_utf8_lossy(said).trim().to_owned()
}

/// The top of the worktree that `directory` is in.
fn root_of(directory: &Path) -> Result<PathBuf, Refusal> {
    let said = git(
        directory,
        None,
        &["rev-parse", "--show-toplevel"],
        &[],
        CAPTURE_MOST,
    )
    .map_err(|_| Refusal::NotGit)?;
    Ok(PathBuf::from(line(&said)))
}

fn git_path(root: &Path, name: &str) -> Result<PathBuf, Refusal> {
    let said = git(
        root,
        None,
        &["rev-parse", "--git-path", name],
        &[],
        CAPTURE_MOST,
    )?;
    Ok(root.join(line(&said)))
}

/// The tree of the files as they are now.
fn tree_of(root: &Path, most: Duration) -> Result<String, Refusal> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let index = git_path(
        root,
        &format!("orcxide-index-{}-{next}", std::process::id()),
    )?;
    // A copy of the index, so that files that did not change are not read again.
    let own = git_path(root, "index")?;
    if own.exists() {
        fs::copy(&own, &index)?;
    }
    let made = git(root, Some(&index), &["add", "--all"], &[], most)
        .and_then(|_| git(root, Some(&index), &["write-tree"], &[], most));
    let _ = fs::remove_file(&index);
    made.map(|said| line(&said))
}

/// Commit `tree` under `space`, keeping the newest [`KEPT`] there.
fn keep(
    root: &Path,
    space: &str,
    millis: u64,
    message: &str,
    tree: &str,
) -> Result<String, Refusal> {
    let commit = line(&git(
        root,
        None,
        &["commit-tree", tree, "-m", message],
        &[],
        CAPTURE_MOST,
    )?);
    let name = format!("{space}/{millis:013}-{}", &commit[..commit.len().min(12)]);
    git(
        root,
        None,
        &["update-ref", &name, &commit],
        &[],
        CAPTURE_MOST,
    )?;
    let old = git(
        root,
        None,
        &[
            "for-each-ref",
            "--sort=-refname",
            "--format=%(refname)",
            space,
        ],
        &[],
        CAPTURE_MOST,
    )?;
    for name in String::from_utf8_lossy(&old).lines().skip(KEPT) {
        git(root, None, &["update-ref", "-d", name], &[], CAPTURE_MOST)?;
    }
    Ok(name)
}

/// What tells the message that a snapshot was taken before.
fn mark(words: &str) -> String {
    // FNV-1a: the same in every build, unlike the hashers of the standard library.
    let hash = words
        .trim()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("message {hash:016x}")
}

/// Keep the files of the worktree of `directory` as they are before `words` is sent, at `millis` since 1970.
///
/// # Errors
///
/// When it is not a Git worktree, or Git does not finish in time.
pub fn capture(directory: &Path, words: &str, millis: u64) -> Result<(), Refusal> {
    let root = root_of(directory)?;
    let tree = tree_of(&root, CAPTURE_MOST)?;
    keep(&root, SNAPSHOTS, millis, &mark(words), &tree)?;
    Ok(())
}

/// How long a message may take from its snapshot to the record of the agent.
const RECORDED_WITHIN: u64 = 10 * 60;

/// The snapshot taken before `words`, which the agent recorded at `at` seconds since 1970.
fn snapshot(root: &Path, words: &str, at: u64) -> Result<String, Refusal> {
    let said = git(
        root,
        None,
        &[
            "for-each-ref",
            "--sort=-refname",
            "--format=%(refname) %(objectname) %(contents:subject)",
            SNAPSHOTS,
        ],
        &[],
        CAPTURE_MOST,
    )?;
    let wanted = mark(words);
    String::from_utf8_lossy(&said)
        .lines()
        .find_map(|line| {
            let (name, rest) = line.split_once(' ')?;
            let (commit, subject) = rest.split_once(' ')?;
            let millis = name.rsplit('/').next()?.split('-').next()?;
            let taken = millis.parse::<u64>().ok()? / 1000;
            let near = taken <= at + 2 && at <= taken + RECORDED_WITHIN;
            (near && subject == wanted).then(|| commit.to_owned())
        })
        .ok_or(Refusal::NoSnapshot)
}

/// What differs between the files now and the tree of `commit`; submodules are left as they are.
fn differences(root: &Path, commit: &str) -> Result<(String, Vec<Change>), Refusal> {
    let now = tree_of(root, RESTORE_MOST)?;
    let said = git(
        root,
        None,
        &["diff-tree", "-r", "-z", "--no-renames", commit, &now],
        &[],
        RESTORE_MOST,
    )?;
    let mut changes = Vec::new();
    let mut parts = said.split(|&b| b == 0);
    while let (Some(head), Some(path)) = (parts.next(), parts.next()) {
        let head = String::from_utf8_lossy(head);
        // `:<mode then> <mode now> <object then> <object now> <status>`
        let words: Vec<&str> = head.trim_start_matches(':').split(' ').collect();
        let [then, mode, _, _, status] = words[..] else {
            continue;
        };
        if then == "160000" || mode == "160000" {
            continue;
        }
        let Ok(path) = String::from_utf8(path.to_vec()) else {
            return Err(Refusal::Failed(
                "a file name is not UTF-8; nothing was changed".to_owned(),
            ));
        };
        let kind = match status {
            "A" => Kind::Delete,
            "D" => Kind::Create,
            _ => Kind::Replace,
        };
        changes.push(Change { path, kind });
    }
    Ok((now, changes))
}

/// What putting back the files as they were before `words` would do. Nothing is changed.
///
/// # Errors
///
/// When there is no snapshot to put back.
pub fn preview(directory: &Path, words: &str, at: u64) -> Result<Preview, Refusal> {
    let root = root_of(directory)?;
    let commit = snapshot(&root, words, at)?;
    let (_, changes) = differences(&root, &commit)?;
    Ok(Preview {
        root,
        commit,
        changes,
    })
}

/// Put the files back as `preview` said, keeping what is there now in a ref of its own first. It refuses, changing
/// nothing, when the files changed since the preview in a way that was not said.
///
/// # Errors
///
/// When nothing was changed.
pub fn restore(preview: &Preview, millis: u64) -> Result<Restored, Refusal> {
    let root = &preview.root;
    if git_path(root, "index.lock")?.exists() {
        return Err(Refusal::IndexLocked);
    }
    let (now, changes) = differences(root, &preview.commit)?;
    let unsaid = changes.iter().any(|c| !preview.changes.contains(c));
    if unsaid {
        return Err(Refusal::Failed(
            "the files changed while you were asked".to_owned(),
        ));
    }
    let backup = keep(root, BACKUPS, millis, "before a rewind", &now)?;
    let mut failed = Vec::new();
    let mut kept = Vec::new();
    for change in &changes {
        if change.kind != Kind::Delete {
            kept.extend_from_slice(change.path.as_bytes());
            kept.push(0);
            continue;
        }
        let file = root.join(&change.path);
        if let Err(error) = fs::remove_file(&file) {
            failed.push(format!("{}: {error}", change.path));
            continue;
        }
        // The directories that only held what goes.
        let mut above = file.parent();
        while let Some(directory) = above.filter(|d| *d != root.as_path()) {
            if fs::remove_dir(directory).is_err() {
                break;
            }
            above = directory.parent();
        }
    }
    if !kept.is_empty() {
        let source = format!("--source={}", preview.commit);
        let restored = git(
            root,
            None,
            &[
                "--literal-pathspecs",
                "restore",
                &source,
                "--worktree",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            &kept,
            RESTORE_MOST,
        );
        if let Err(Refusal::Failed(why)) = restored {
            failed.push(why);
        }
    }
    Ok(if failed.is_empty() {
        Restored::Done(backup)
    } else {
        Restored::Partly {
            backup,
            why: failed.join("\n"),
        }
    })
}

#[cfg(test)]
mod tests;
