//! The two sides of the files of a pull request, which `gh pr diff` gives only the changed lines of.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917bc5a):
//! src/main/github/pull-requests/files/pull-request-file-contents.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::fmt::Write as _;

use orcxide_core::{patch_ends, patch_of_text};

use super::Gh;
use super::item::{Target, clean};

/// What one side of a file may hold, as in Orca.
const MOST_BYTES: usize = 8 * 1024 * 1024;
/// Each file takes up to two requests, which count against the limit of the account.
pub const MOST_FILES: usize = 100;
/// How many files are asked for at once.
const AT_ONCE: usize = 4;

/// A file of a pull request before and after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sides {
    pub old_path: String,
    pub path: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// The commit that the pull request started from. The tip of the base branch would show what came there since as
/// taken back.
fn merge_base(gh: &Gh, target: &Target, base: &str, head: &str) -> Option<String> {
    // GitHub lists the changed files only on the first page; the commit is on every page.
    let compare = target.api(&format!("compare/{base}...{head}?per_page=1&page=2"));
    let answer = gh
        .json(&["api", "--hostname", &target.host, &compare])
        .ok()?;
    commit_name(answer["merge_base_commit"]["sha"].as_str()?)
}

fn commit_name(name: &str) -> Option<String> {
    (name.len() == 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| name.to_owned())
}

/// A path as a part of an address.
fn encoded(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The text of the file at `path` in `commit`; nothing when it is not text or too large.
fn content(gh: &Gh, target: &Target, path: &str, commit: &str) -> Option<String> {
    let address = target.api(&format!("contents/{}?ref={commit}", encoded(path)));
    let bytes = gh
        .run(
            &[
                "api",
                "--hostname",
                &target.host,
                "-H",
                "Accept: application/vnd.github.raw",
                &address,
            ],
            None,
        )
        .ok()?;
    if bytes.len() > MOST_BYTES || bytes.contains(&0) {
        return None;
    }
    Some(clean(&String::from_utf8(bytes).ok()?))
}

fn sides_of(gh: &Gh, target: &Target, part: &str, base: &str, head: &str) -> Option<Sides> {
    if !patch_of_text(part) {
        return None;
    }
    let (old, new) = patch_ends(part);
    // A side that cannot be read leaves the file as `gh` gave it: empty text would show all of it as changed.
    let read = |path: &Option<String>, commit: &str| {
        path.as_ref().map_or(Some(None), |path| {
            content(gh, target, path, commit).map(Some)
        })
    };
    let (old_text, new_text) = (read(&old, base)?, read(&new, head)?);
    let name = new.or_else(|| old.clone())?;
    Some(Sides {
        old_path: clean(&old.unwrap_or_else(|| name.clone())),
        path: clean(&name),
        old: old_text,
        new: new_text,
    })
}

/// The sides of the files of the parts of the patch, in their order; `None` for one that is not read. All are `None`
/// when GitHub does not say where the pull request started.
pub fn read(
    gh: &Gh,
    target: &Target,
    parts: &[String],
    base: &str,
    head: &str,
) -> Vec<Option<Sides>> {
    let mut found: Vec<Option<Sides>> = parts.iter().map(|_| None).collect();
    let (Some(base), Some(head)) = (commit_name(base), commit_name(head)) else {
        return found;
    };
    let Some(start) = merge_base(gh, target, &base, &head) else {
        return found;
    };
    let wanted = parts.len().min(MOST_FILES);
    let (parts, start, head) = (&parts[..wanted], &start, &head);
    for (chunk, into) in parts
        .chunks(AT_ONCE)
        .zip(found[..wanted].chunks_mut(AT_ONCE))
    {
        std::thread::scope(|scope| {
            let asked: Vec<_> = chunk
                .iter()
                .map(|part| scope.spawn(move || sides_of(gh, target, part, start, head)))
                .collect();
            for (into, asked) in into.iter_mut().zip(asked) {
                *into = asked.join().ok().flatten();
            }
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_written_into_an_address_and_only_a_commit_is_asked_of() {
        assert_eq!(encoded("a b/é#?.rs"), "a%20b/%C3%A9%23%3F.rs");
        assert_eq!(commit_name("main"), None);
    }
}
