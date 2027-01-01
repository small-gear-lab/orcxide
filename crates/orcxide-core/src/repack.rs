// Ported from Orca, at commit 219953a35e:
//   src/main/git/refs/maintenance/repo-pack-repack-maintenance.ts
//   src/main/git/refs/maintenance/repo-pack-repack-guards.ts
//   src/main/git/refs/maintenance/repo-pack-repack-config.ts
//   src/shared/git/maintenance/repo-ref-maintenance-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

//! Combining the pack files of a repository that has collected too many, which makes every `git` slow. Git does the
//! work: `maintenance run --task=geometric-repack`, told to remove no object that nothing reaches.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::git;

/// So many packs are combined.
pub const PACKS: usize = 128;
/// And so many even while an agent works in the repository.
pub const PACKS_WHILE_BUSY: usize = 512;
/// How long git's own `gc.pid` is taken for a collection that runs.
const COLLECTING: Duration = Duration::from_hours(12);

/// What became of one look at a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repack {
    /// Too few packs to bother.
    Few,
    /// The git there is older than 2.56, where a reader could miss objects while packs are removed.
    OldGit,
    /// The configuration says that git is not to tidy up by itself.
    OptedOut,
    /// Removing packs of this repository could lose something, or it is shallow and those are left alone.
    Protected,
    /// Something else is at work in it.
    Later,
    Done,
    Failed(String),
}

/// Combine the packs of the repository at `path` when there are `at_least` of them. A shallow clone only with
/// `shallow`.
#[must_use]
pub fn repack(path: &Path, shallow: bool, at_least: usize) -> Repack {
    match try_repack(path, shallow, at_least) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn try_repack(path: &Path, shallow: bool, at_least: usize) -> Result<Repack, Repack> {
    let failed = |error: crate::Error| Repack::Failed(error.to_string());
    // The count is cheap, so it comes before everything else.
    let found = git::run(
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--git-path",
            "objects",
            "--is-shallow-repository",
        ],
    )
    .map_err(failed)?;
    let mut lines = found.lines();
    let (Some(common), Some(objects), Some(is_shallow)) =
        (lines.next(), lines.next(), lines.next())
    else {
        return Err(Repack::Failed(found));
    };
    let (common, objects) = (PathBuf::from(common), PathBuf::from(objects));
    let packs = objects.join("pack");
    if packs_of(&packs).eligible < at_least {
        return Ok(Repack::Few);
    }
    if !new_enough(&git::run(path, &["--version"]).map_err(failed)?) {
        return Err(Repack::OldGit);
    }
    // Objects kept elsewhere, or borrowed from another repository, are not to be rearranged.
    if objects != common.join("objects") || borrows(&objects) || (is_shallow == "true" && !shallow)
    {
        return Err(Repack::Protected);
    }
    let guards = Guards::read(path);
    if guards.opted_out {
        return Err(Repack::OptedOut);
    }
    let found = packs_of(&packs);
    // A partial clone is left alone, which Orca repacks and then indexes again.
    if guards.protected
        || found.bitmap
        || found.promisor
        || (!guards.multi_pack_index && found.multi_pack_index)
    {
        return Err(Repack::Protected);
    }
    if collecting(&common) || objects.join("maintenance.lock").exists() {
        return Err(Repack::Later);
    }
    let multi_pack_index = format!("core.multiPackIndex={}", guards.multi_pack_index);
    let mut arguments = vec!["-c", multi_pack_index.as_str()];
    for setting in [
        "gc.cruftPacks=true",
        "gc.pruneExpire=never",
        "repack.updateServerInfo=false",
        "repack.writeBitmaps=false",
        "pack.writeBitmaps=false",
        "repack.packKeptObjects=false",
        "pack.threads=1",
        "repack.cruftThreads=1",
    ] {
        arguments.extend(["-c", setting]);
    }
    arguments.extend([
        "maintenance",
        "run",
        "--task=geometric-repack",
        "--no-detach",
        "--quiet",
    ]);
    let output = git::command(path)
        // Nothing is fetched for this.
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(arguments)
        .output()
        .map_err(|error| Repack::Failed(error.to_string()))?;
    if output.status.success() {
        Ok(Repack::Done)
    } else {
        Err(Repack::Failed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

fn new_enough(version: &str) -> bool {
    let Some(number) = version.trim().strip_prefix("git version ") else {
        return false;
    };
    let number = number.split(' ').next().unwrap_or_default();
    let mut parts = number.split('.');
    let mut next = || parts.next().and_then(|part| part.parse::<u32>().ok());
    let (Some(major), Some(minor), Some(_)) = (next(), next(), next()) else {
        return false;
    };
    (major, minor) >= (2, 56)
}

fn borrows(objects: &Path) -> bool {
    match fs::read_to_string(objects.join("info/alternates")) {
        Ok(text) => text
            .lines()
            .any(|line| !line.is_empty() && !line.starts_with('#')),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

fn collecting(common: &Path) -> bool {
    match fs::metadata(common.join("gc.pid")).and_then(|found| found.modified()) {
        Ok(since) => SystemTime::now()
            .duration_since(since)
            .is_ok_and(|age| age <= COLLECTING),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

#[derive(Default)]
struct Packs {
    /// Those that a repack may combine: not kept, and not the pack of what nothing reaches.
    eligible: usize,
    bitmap: bool,
    promisor: bool,
    multi_pack_index: bool,
}

fn packs_of(directory: &Path) -> Packs {
    let mut found = Packs::default();
    let mut packs = Vec::new();
    let mut excluded = Vec::new();
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = name.strip_suffix(".pack") {
            packs.push(stem.to_owned());
        } else if let Some(stem) = name
            .strip_suffix(".keep")
            .or_else(|| name.strip_suffix(".mtimes"))
        {
            excluded.push(stem.to_owned());
        } else if name.ends_with(".bitmap") {
            found.bitmap = true;
        } else if name.ends_with(".promisor") {
            found.promisor = true;
        } else if name == "multi-pack-index" {
            found.multi_pack_index = true;
        }
    }
    found.eligible = packs.iter().filter(|stem| !excluded.contains(stem)).count();
    found
}

/// What the configuration says about tidying up.
struct Guards {
    opted_out: bool,
    protected: bool,
    multi_pack_index: bool,
}

impl Guards {
    fn read(path: &Path) -> Self {
        // It fails when nothing of it is set.
        let text = git::run(
            path,
            &[
                "config",
                "--get-regexp",
                "-z",
                "^(maintenance\\.auto|maintenance\\.geometric-repack\\.(auto|enabled)|gc\\.auto|gc\\.autopacklimit|gc\\.repackfilter|gc\\.repackfilterto|extensions\\.preciousobjects|core\\.multipackindex|extensions\\.partialclone|remote\\..+\\.(promisor|partialclonefilter))$",
            ],
        )
        .unwrap_or_default();
        Self::of(&text)
    }

    /// The records of `git config --get-regexp -z`, where the last one of a name wins.
    fn of(records: &str) -> Self {
        let (mut automatic, mut geometric, mut geometric_auto) = (true, true, true);
        let (mut collect, mut pack_limit, mut multi_pack_index) = (true, true, true);
        let (mut filter, mut filter_to, mut precious, mut partial) = (false, false, false, false);
        for record in records.split('\0').filter(|record| !record.is_empty()) {
            let (key, value) = match record.split_once('\n') {
                Some((key, value)) => (key, Some(value.trim())),
                None => (record, None),
            };
            let key = key.trim().to_lowercase();
            let number = value.and_then(number);
            match key.as_str() {
                "maintenance.auto" => automatic = truth(value, false),
                "maintenance.geometric-repack.auto" => geometric_auto = number != Some(0),
                "maintenance.geometric-repack.enabled" => geometric = truth(value, false),
                "gc.auto" => collect = number.is_none_or(|number| number > 0),
                "gc.autopacklimit" => pack_limit = number.is_none_or(|number| number > 0),
                "gc.repackfilter" => filter = value.is_some_and(|value| !value.is_empty()),
                "gc.repackfilterto" => filter_to = value.is_some_and(|value| !value.is_empty()),
                "extensions.preciousobjects" => precious = truth(value, true),
                "core.multipackindex" => multi_pack_index = truth(value, false),
                "extensions.partialclone" => {
                    partial |= value.is_some_and(|value| !value.is_empty());
                }
                _ if key.ends_with(".promisor") => partial |= truth(value, true),
                _ if key.ends_with(".partialclonefilter") => partial = true,
                _ => {}
            }
        }
        Self {
            opted_out: !(automatic && geometric && geometric_auto && collect && pack_limit),
            protected: filter || filter_to || precious || partial,
            multi_pack_index,
        }
    }
}

/// A number of git's configuration, with its `k`, `m` or `g`.
fn number(value: &str) -> Option<i64> {
    let (digits, unit) = match value.chars().last()?.to_ascii_lowercase() {
        'k' => (&value[..value.len() - 1], 1024),
        'm' => (&value[..value.len() - 1], 1024 * 1024),
        'g' => (&value[..value.len() - 1], 1024 * 1024 * 1024),
        _ => (value, 1),
    };
    digits.parse::<i64>().ok()?.checked_mul(unit)
}

fn truth(value: Option<&str>, otherwise: bool) -> bool {
    // A name without a value is yes.
    let Some(value) = value else { return true };
    match value.to_ascii_lowercase().as_str() {
        "" | "false" | "no" | "off" => false,
        "true" | "yes" | "on" => true,
        _ => number(value).map_or(otherwise, |number| number != 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A repository with a pack for each of `commits` commits.
    fn fragmented(name: &str, commits: usize) -> Scratch {
        let path =
            std::env::temp_dir().join(format!("orcxide-repack-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).expect("directory");
        let run = |arguments: &[&str]| git::run(&path, arguments).expect("git");
        run(&["init", "--quiet"]);
        for at in 0..commits {
            fs::write(path.join("file"), at.to_string()).expect("written");
            run(&["add", "file"]);
            run(&[
                // No maintenance of git's own may run behind the test's back.
                "-c",
                "maintenance.auto=false",
                "-c",
                "gc.auto=0",
                "-c",
                "user.name=a",
                "-c",
                "user.email=a@example.invalid",
                "commit",
                "--quiet",
                "-m",
                "c",
            ]);
            run(&["repack", "-d", "--quiet"]);
        }
        Scratch(path)
    }

    fn eligible(path: &Path) -> usize {
        packs_of(&path.join(".git/objects/pack")).eligible
    }

    #[test]
    fn the_packs_of_a_repository_that_collected_many_are_combined() {
        let repository = fragmented("many", 6);
        let path = &repository.0;
        assert_eq!(eligible(path), 6);
        assert_eq!(repack(path, false, 7), Repack::Few);
        assert_eq!(repack(path, false, 6), Repack::Done);
        assert!(eligible(path) < 6, "{}", eligible(path));
        git::run(path, &["fsck", "--full"]).expect("whole");
        let log = git::run(path, &["rev-list", "--count", "HEAD"]).expect("log");
        assert_eq!(log.trim(), "6");
    }

    #[test]
    fn a_shallow_clone_and_one_that_says_no_are_left_alone() {
        let repository = fragmented("guarded", 3);
        let path = &repository.0;
        let head = git::run(path, &["rev-parse", "HEAD"]).expect("head");
        fs::write(path.join(".git/shallow"), head).expect("written");
        assert_eq!(repack(path, false, 1), Repack::Protected);
        git::run(path, &["config", "gc.auto", "0"]).expect("set");
        assert_eq!(repack(path, true, 1), Repack::OptedOut);
        git::run(path, &["config", "--unset", "gc.auto"]).expect("unset");
        fs::write(path.join(".git/objects/maintenance.lock"), "").expect("written");
        assert_eq!(repack(path, true, 1), Repack::Later);
        fs::remove_file(path.join(".git/objects/maintenance.lock")).expect("removed");
        assert_eq!(repack(path, true, 1), Repack::Done);
    }

    #[test]
    fn git_and_its_configuration_are_read_as_git_reads_them() {
        assert!(new_enough("git version 2.56.0\n"));
        assert!(new_enough("git version 3.0.1 (Apple Git-1)"));
        assert!(!new_enough("git version 2.55.9"));
        assert!(!new_enough("git version 2.56.0-rc1"));
        assert!(!new_enough("git version 2.56"));
        assert!(Guards::of("gc.auto\n0\0").opted_out);
        assert!(!Guards::of("gc.auto\n0\0gc.auto\n1k\0").opted_out);
        assert!(Guards::of("maintenance.auto\n\0").opted_out);
        assert!(Guards::of("extensions.preciousobjects\0").protected);
        assert!(Guards::of("remote.origin.partialclonefilter\nblob:none\0").protected);
        assert!(!Guards::of("core.multipackindex\nfalse\0").multi_pack_index);
    }
}
