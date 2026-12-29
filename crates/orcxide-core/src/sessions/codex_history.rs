// Following a rollout of Codex back into the ones it continues is ported from Orca
// (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/main/native-chat/transcript-history/codex/codex-local-history.ts
//   src/main/native-chat/transcript-history/codex/codex-rollout-history-source.ts
//   src/main/ai-vault/listing/codex-paginated-session-rows.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A thread of Codex whose history was taken back goes on in a rollout of its own, named
//! `rollout-<time>-<thread>_<rollout>.jsonl`, which says with `history_base` how far into an older one it goes.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead as _, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::transcripts;

/// The thread of a rollout and, when it is not the first one of the thread, its own id.
pub(super) fn ids(file: &Path) -> Option<(&str, Option<&str>)> {
    let name = file.file_name()?.to_str()?;
    let name = name.strip_suffix(".zst").unwrap_or(name);
    let name = name.strip_suffix(".jsonl")?.strip_prefix("rollout-")?;
    // `2026-12-29T10-30-04-`
    let ids = name.get(20..)?;
    let (thread, rest) = ids.split_at_checked(36)?;
    match rest.strip_prefix('_') {
        Some(rollout) if rollout.len() == 36 => Some((thread, Some(rollout))),
        None if rest.is_empty() => Some((thread, None)),
        _ => None,
    }
}

/// Of the rollouts of a thread, only the one it goes on in: the ids of the later ones are in the order of time.
pub(super) fn newest(files: &mut Vec<PathBuf>) {
    let mut last: HashMap<String, Option<String>> = HashMap::new();
    for file in files.iter() {
        if let Some((thread, rollout)) = ids(file) {
            let kept = last.entry(thread.to_owned()).or_default();
            *kept = kept.take().max(rollout.map(str::to_owned));
        }
    }
    files.retain(|file| {
        ids(file).is_none_or(|(thread, rollout)| {
            last.get(thread).is_some_and(|l| l.as_deref() == rollout)
        })
    });
}

/// Remove the other rollouts of the thread of `file`.
pub(super) fn remove_older(file: &Path) -> std::io::Result<()> {
    let (Some((thread, _)), Some(sessions)) = (ids(file), file.ancestors().nth(4)) else {
        return Ok(());
    };
    let mut found = Vec::new();
    transcripts(sessions, 3, &mut found);
    for (_, other) in found {
        if other != file && ids(&other).is_some_and(|(of, _)| of == thread) {
            fs::remove_file(other)?;
        }
    }
    Ok(())
}

/// The rollout that holds the thread `id` as it is now, of those under `sessions`.
pub(super) fn of_thread(sessions: &Path, id: &str) -> Option<PathBuf> {
    let mut found = Vec::new();
    transcripts(sessions, 3, &mut found);
    found
        .into_iter()
        .map(|(_, file)| file)
        .filter(|file| {
            ids(file).map_or_else(
                || {
                    let stem = file.file_stem().and_then(|s| s.to_str());
                    stem.is_some_and(|s| s == id || s.ends_with(&format!("-{id}")))
                },
                |(thread, _)| thread == id,
            )
        })
        .max_by_key(|file| ids(file).and_then(|(_, rollout)| rollout.map(str::to_owned)))
}

/// The rollout with the id `id`, plain before compressed, near `file`: `sessions/<year>/<month>/<day>/<file>`.
fn rollout(file: &Path, id: &str) -> Option<PathBuf> {
    fn find(directory: &Path, depth: usize, id: &str, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth > 0 {
                    find(&path, depth - 1, id, found);
                }
            } else if ids(&path).is_some_and(|(thread, own)| own.unwrap_or(thread) == id) {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    find(file.ancestors().nth(4)?, 3, id, &mut found);
    found.sort();
    found.into_iter().next()
}

/// The first record of a rollout.
fn header(file: &Path) -> Option<Value> {
    let mut first = None;
    lines(file, 1024 * 1024, |line| {
        first = serde_json::from_slice(line).ok();
        false
    });
    first
}

/// Each line of the first `bytes` of a rollout, until `line` answers false. A compressed one is unpacked by the
/// `zstd` of the machine.
fn lines(file: &Path, bytes: u64, mut line: impl FnMut(&[u8]) -> bool) -> Option<()> {
    let mut child = None;
    let read: Box<dyn Read> = if file.extension().is_some_and(|e| e == "zst") {
        let mut started = Command::new("zstd")
            .args(["--decompress", "--stdout", "--quiet", "--"])
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let out = started.stdout.take()?;
        child = Some(started);
        Box::new(out)
    } else {
        Box::new(fs::File::open(file).ok()?)
    };
    for read in BufReader::new(read.take(bytes))
        .split(b'\n')
        .map_while(Result::ok)
    {
        if !line(&read) {
            break;
        }
    }
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    Some(())
}

/// Each record of the thread as far as `file` holds it: what it continues from older rollouts first. An older one
/// that is gone is passed over.
pub(super) fn each_record(file: &Path, mut record: impl FnMut(Value)) -> Option<()> {
    let mut chain = vec![(file.to_owned(), u64::MAX)];
    let mut seen = HashSet::new();
    let mut at = file.to_owned();
    while seen.insert(at.clone()) {
        let base = header(&at).and_then(|header| {
            let base = header.pointer("/payload/history_base")?;
            let id = base.get("thread_id")?.as_str()?.to_owned();
            Some((id, base.get("end_byte_offset")?.as_u64()?))
        });
        let Some((older, end)) = base.and_then(|(id, end)| Some((rollout(&at, &id)?, end))) else {
            break;
        };
        chain.push((older.clone(), end));
        at = older;
    }
    let mut read = Some(());
    for (file, end) in chain.into_iter().rev() {
        read = lines(&file, end, |line| {
            if let Ok(value) = serde_json::from_slice(line) {
                record(value);
            }
            true
        });
    }
    read
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use super::super::testing::Place;
    use super::{each_record, ids, newest, of_thread};

    const THREAD: &str = "01a2bf6b-33fb-7f83-a5e3-e2f94683f5e1";
    const SECOND: &str = "01a2bf6b-3592-7ea2-a4f8-f7d133ed6a7c";

    fn name(time: &str, rollout: &str) -> String {
        format!("codex/sessions/2026/12/29/rollout-2026-12-29T10-30-{time}-{rollout}.jsonl")
    }

    #[test]
    fn a_thread_is_read_from_the_rollout_it_goes_on_in() {
        let place = Place::new("codex-history");
        let first = format!(
            "{}\n{}\n",
            json!({"type": "session_meta", "payload": {"id": THREAD}}),
            json!({"n": 1})
        );
        place.write(
            &name("03", THREAD),
            &format!("{first}{}\n", json!({"n": 2})),
        );
        let header = json!({"type": "session_meta", "payload": {"id": THREAD,
            "history_base": {"thread_id": THREAD, "end_byte_offset": first.len()}}});
        let second = name("04", &format!("{THREAD}_{SECOND}"));
        place.write(&second, &format!("{header}\n{}\n", json!({"n": 3})));
        let second = place.path(&second);
        assert_eq!(ids(&second), Some((THREAD, Some(SECOND))));
        assert_eq!(ids(Path::new("rollout-1.jsonl")), None);

        let mut read = Vec::new();
        each_record(&second, |record| read.extend(record["n"].as_u64())).expect("read");
        assert_eq!(read, [1, 3]);

        let mut files: Vec<PathBuf> = vec![place.path(&name("03", THREAD)), second.clone()];
        newest(&mut files);
        assert_eq!(files, std::slice::from_ref(&second));
        let sessions = place.path("codex/sessions");
        assert_eq!(of_thread(&sessions, THREAD), Some(second));
        assert_eq!(of_thread(&sessions, SECOND), None);
    }
}
