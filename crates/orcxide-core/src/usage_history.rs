//! What Claude Code, Codex, `OpenCode` and Muse used, read from what they keep on this computer.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028):
//! `src/main/claude-usage/{transcript-record-parser,claude-usage-dedupe-key,usage-aggregation,claude-usage-report-aggregation,claude-usage-session-rows,worktree-attribution}.ts`,
//! `src/main/codex-usage/{codex-usage-record-parser,codex-usage-token-delta,codex-session-file-discovery}.ts` and
//! `src/main/usage/{rollups,reporting,worktree-attribution}`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod opencode;
mod parse;
mod pricing;
mod report;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use report::{Query, Range, Report, Row, Scope, SessionRow, Summary, Worktree};

/// Whose transcripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Claude,
    Codex,
    OpenCode,
    Muse,
}

/// Tokens of one request, or of many. For Claude `input` leaves out what the cache held; for Codex it includes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `cache_write` that is kept for an hour.
    pub cache_write_1h: u64,
    pub reasoning: u64,
    pub total: u64,
}

impl Tokens {
    const fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.cache_write_1h += other.cache_write_1h;
        self.reasoning += other.reasoning;
        self.total += other.total;
    }
}

/// One answer of a model.
#[derive(Debug, Clone)]
struct Event {
    session: String,
    /// Seconds since 1970.
    at: i64,
    model: Option<String>,
    cwd: Option<String>,
    branch: Option<String>,
    tokens: Tokens,
    /// The same answer can be in several transcripts, as a fork copies what was before it.
    key: Option<String>,
    /// A turn of Codex's fast tier, which costs more.
    fast: bool,
    /// The cost in dollars that the agent itself recorded.
    cost: Option<f64>,
}

#[derive(Debug)]
struct File {
    length: u64,
    modified: Option<SystemTime>,
    events: Vec<Event>,
}

/// The transcripts that were read, kept so that only changed files are read again.
#[derive(Debug, Default)]
pub struct Log {
    files: BTreeMap<(Source, PathBuf), File>,
}

impl Log {
    /// Reads the transcripts in the homes of an agent: `~/.claude` or `~/.codex`, and those of added accounts.
    pub fn scan(&mut self, source: Source, homes: &[PathBuf]) {
        let mut found = Vec::new();
        for home in homes {
            match source {
                Source::Claude => {
                    walk(&home.join("projects"), &mut found);
                    walk(&home.join("transcripts"), &mut found);
                }
                Source::Codex => {
                    walk(&home.join("sessions"), &mut found);
                    walk(&home.join("archived_sessions"), &mut found);
                }
                // The data directory, or the one database that is named.
                Source::OpenCode => found.extend(opencode::databases(home)),
                Source::Muse => walk(home, &mut found),
            }
        }
        // A plain log goes before its compressed twin, as in Orca.
        let plain: std::collections::HashSet<PathBuf> = found.iter().cloned().collect();
        found.retain(|path| {
            path.extension().is_none_or(|e| e != "zst") || !plain.contains(&path.with_extension(""))
        });
        if source == Source::Muse {
            found.retain(|path| path.ends_with("session.jsonl"));
        }
        self.files
            .retain(|(of, path), _| *of != source || found.contains(path));
        for path in found {
            self.read(source, path);
        }
    }

    /// Read one transcript, unless it is as it was when last read.
    fn read(&mut self, source: Source, path: PathBuf) {
        let Ok(metadata) = std::fs::metadata(&path) else {
            return;
        };
        let (mut length, mut modified) = (metadata.len(), metadata.modified().ok());
        if source == Source::OpenCode {
            // It writes ahead of the database: new turns can change only that file.
            let mut ahead = path.clone().into_os_string();
            ahead.push("-wal");
            if let Ok(ahead) = std::fs::metadata(ahead)
                && ahead.len() > 0
            {
                length += ahead.len();
                modified = modified.max(ahead.modified().ok());
            }
        }
        let key = (source, path);
        let same = self.files.get(&key);
        if same.is_some_and(|f| f.length == length && f.modified == modified) {
            return;
        }
        let text = || Some(String::from_utf8_lossy(&std::fs::read(&key.1).ok()?).into_owned());
        let codex = || {
            if key.1.extension().is_some_and(|e| e == "zst") {
                unpacked(&key.1)
            } else {
                text()
            }
        };
        let events = match source {
            Source::Claude => text().map(|text| parse::claude(&text, &session_of(&key.1))),
            Source::Codex => codex().map(|text| parse::codex(&text, &session_of(&key.1))),
            Source::OpenCode => Some(opencode::read(&key.1)),
            Source::Muse => text().map(|text| parse::muse(&text, &muse_session_of(&key.1))),
        };
        let Some(events) = events else {
            return;
        };
        let file = File {
            length,
            modified,
            events,
        };
        self.files.insert(key, file);
    }

    /// Each answer once, in the order of the files.
    fn events(&self, source: Source) -> Vec<Event> {
        let mut events: Vec<Event> = Vec::new();
        let mut known = std::collections::HashMap::<&str, usize>::new();
        let mut files: Vec<_> = self
            .files
            .iter()
            .filter(|((of, _), _)| *of == source)
            .collect();
        // The live database of OpenCode claims what a copy of it also holds.
        files.sort_by_key(|((_, path), _)| !path.ends_with("opencode.db"));
        for event in files.into_iter().flat_map(|(_, file)| &file.events) {
            let Some(key) = &event.key else {
                events.push(event.clone());
                continue;
            };
            let Some(&at) = known.get(key.as_str()) else {
                known.insert(key, events.len());
                events.push(event.clone());
                continue;
            };
            // Claude writes an answer in several records, each with what was counted until then.
            if source == Source::Claude {
                let (kept, new) = (&mut events[at].tokens, &event.tokens);
                kept.input = kept.input.max(new.input);
                kept.output = kept.output.max(new.output);
                kept.cache_read = kept.cache_read.max(new.cache_read);
                kept.cache_write = kept.cache_write.max(new.cache_write);
                kept.cache_write_1h = kept.cache_write_1h.max(new.cache_write_1h);
                kept.total = kept.total.max(new.total);
            }
        }
        events
    }
}

/// What one session used since `since`.
///
/// Its transcript counts, and those of its subagents, which Claude Code keeps in a directory named as the
/// transcript. The answer is the tokens, and the estimated cost in dollars when every model has a price; none when
/// nothing of it can be read.
#[must_use]
pub fn spent(source: Source, transcript: &Path, since: i64) -> Option<(u64, Option<f64>)> {
    let mut files = vec![transcript.to_owned()];
    walk(&transcript.with_extension("").join("subagents"), &mut files);
    let mut log = Log::default();
    for path in files {
        log.read(source, path);
    }
    let events = log.events(source);
    let mut events = events.iter().filter(|event| event.at >= since).peekable();
    events.peek()?;
    let mut tokens = 0;
    let mut cost = Some(0.0);
    for event in events {
        tokens += event.tokens.total;
        let priced = pricing::cost(source, event.model.as_deref(), &event.tokens, event.fast);
        cost = cost.zip(priced).map(|(sum, one)| sum + one);
    }
    Some((tokens, cost))
}

/// A compressed rollout, as the `zstd` of the machine unpacks it. None when it cannot be unpacked whole.
fn unpacked(path: &Path) -> Option<String> {
    let out = std::process::Command::new("zstd")
        .args(["--decompress", "--stdout", "--quiet", "--"])
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn session_of(path: &Path) -> String {
    let plain = path.with_extension("");
    let path = match path.extension() {
        Some(e) if e == "zst" => &plain,
        _ => path,
    };
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The session of a log of Muse is the directory under its day; logs of subagents count for it.
fn muse_session_of(path: &Path) -> String {
    let above = |path: &Path| path.parent().map(Path::to_owned);
    let mut directory = above(path);
    while let Some(found) = directory.as_deref() {
        let parent = found.parent();
        if parent
            .and_then(Path::file_name)
            .is_some_and(|n| n == "subagent")
        {
            directory = parent.and_then(above);
            continue;
        }
        break;
    }
    directory
        .as_deref()
        .and_then(Path::file_name)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn walk(directory: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, found);
        } else if kind.is_file() && is_log(&path) {
            found.push(path);
        }
    }
}

/// A log, plain or as Codex compresses its old ones.
fn is_log(path: &Path) -> bool {
    let plain = match path.extension() {
        Some(e) if e == "zst" => path.with_extension(""),
        _ => path.to_owned(),
    };
    plain.extension().is_some_and(|e| e == "jsonl")
}
