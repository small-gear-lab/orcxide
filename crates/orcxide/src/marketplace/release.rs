// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/plugins/catalog/plugin-catalog-release.ts, plugin-catalog.ts,
//   src/main/plugins/artifacts/plugin-content-hash.ts, src/main/plugins/catalog/plugin-auto-updater.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Releases that a catalog vouches for: the exact commit and bytes of a version of a plugin. Only those are
//! installed without being asked, once they have stayed listed for a while.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::images::Images;
use crate::i18n::trf;

/// How often the catalogs are looked at for updates, as in Orca.
pub const INTERVAL: Duration = Duration::from_hours(6);
/// How long after the start the first look is, as in Orca.
pub const STARTUP: Duration = Duration::from_secs(60);
/// A release stays listed this long before it installs unasked, so that it can still be taken down.
pub const HOLD: u64 = 12 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// The `version` of `plugin.toml`.
    pub version: String,
    /// The full SHA-1 commit of the files.
    pub commit: String,
    /// Of the files as they are installed; see [`content_hash`].
    #[serde(rename = "contentHash")]
    pub content_hash: String,
    /// The oldest orcxide that can use it.
    #[serde(
        default,
        rename = "minimumOrcxide",
        skip_serializing_if = "Option::is_none"
    )]
    pub minimum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Images>,
}

fn hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Release {
    pub fn well_formed(&self) -> bool {
        (1..=128).contains(&self.version.len())
            && hex(&self.commit, 40)
            && hex(&self.content_hash, 64)
    }

    /// Whether this orcxide can use it.
    pub fn fits(&self, host: &str) -> bool {
        let minimum = self.minimum.as_deref();
        minimum.is_none_or(|minimum| compare(minimum, host) != Ordering::Greater)
    }
}

/// The release to offer: the first, which is the newest, that this orcxide can use; else the one that needs the
/// least newer one, so that the list can say which.
pub fn offered<'a>(releases: &'a [Release], host: &str) -> Option<&'a Release> {
    releases
        .iter()
        .find(|release| release.fits(host))
        .or_else(|| {
            let needs = |release: &'a Release| release.minimum.as_deref().unwrap_or("0");
            releases.iter().min_by(|a, b| compare(needs(a), needs(b)))
        })
}

/// The order of two versions, `1.2.0-rc.1` being before `1.2.0`.
pub fn compare(a: &str, b: &str) -> Ordering {
    fn parts(version: &str) -> (Vec<u64>, Option<&str>) {
        let version = version.split('+').next().unwrap_or_default();
        let (numbers, pre) = version
            .split_once('-')
            .map_or((version, None), |(numbers, pre)| (numbers, Some(pre)));
        let numbers = numbers.split('.').map(|part| part.parse().unwrap_or(0));
        (numbers.collect(), pre)
    }
    let ((a, a_pre), (b, b_pre)) = (parts(a), parts(b));
    let at = |numbers: &[u64], i: usize| numbers.get(i).copied().unwrap_or(0);
    (0..a.len().max(b.len()))
        .map(|i| at(&a, i).cmp(&at(&b, i)))
        .find(|order| order.is_ne())
        .unwrap_or_else(|| match (a_pre, b_pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        })
}

fn files(directory: &Path, root: bool, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    // The order of JavaScript, which Orca hashes in.
    entries.sort_by_cached_key(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.encode_utf16().collect::<Vec<u16>>()
    });
    for entry in entries {
        if root && entry.file_name() == ".git" {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files(&entry.path(), false, found)?;
        } else if kind.is_file() {
            found.push(entry.path());
        } else {
            let name = entry.file_name().to_string_lossy().into_owned();
            return Err(std::io::Error::other(trf(
                "The plugin holds a file that cannot be installed: {}",
                &[&name],
            )));
        }
    }
    Ok(())
}

/// The hash that Orca computes of the files of a plugin: of each path and its bytes, in the order of the paths.
pub fn content_hash(directory: &Path) -> Result<String, String> {
    let read = || -> std::io::Result<String> {
        let mut found = Vec::new();
        files(directory, true, &mut found)?;
        let mut hash = Sha256::new();
        hash.update(b"orca-plugin-tree-v1\0");
        for file in found {
            let name = file
                .strip_prefix(directory)
                .map_err(std::io::Error::other)?;
            let name = name.to_string_lossy();
            let bytes = fs::read(&file)?;
            hash.update((name.len() as u64).to_be_bytes());
            hash.update(name.as_bytes());
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(&bytes);
        }
        Ok(digest(hash))
    };
    read().map_err(|error| error.to_string())
}

fn digest(hash: Sha256) -> String {
    use std::fmt::Write as _;
    let hash = hash.finalize();
    hash.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The SHA-256 of `bytes`, in hex.
pub fn sha256(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    digest(hash)
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use super::{Release, compare, content_hash, offered};

    #[test]
    fn versions_are_ordered_and_one_that_fits_is_offered() {
        assert_eq!(compare("1.10.0", "1.9.9"), Ordering::Greater);
        assert_eq!(compare("1.2", "1.2.0"), Ordering::Equal);
        assert_eq!(compare("1.2.0-rc.1", "1.2.0"), Ordering::Less);
        let release = |version: &str, minimum: &str| Release {
            version: version.to_owned(),
            commit: "a".repeat(40),
            content_hash: "b".repeat(64),
            minimum: Some(minimum.to_owned()),
            images: None,
        };
        let releases = [
            release("3", "9.0.0"),
            release("2", "1.0.0"),
            release("1", "0.1.0"),
        ];
        assert_eq!(
            offered(&releases, "2.0.0").map(|r| r.version.as_str()),
            Some("2")
        );
        // None fits: the one that needs the least newer one.
        assert_eq!(
            offered(&releases, "0.0.1").map(|r| r.version.as_str()),
            Some("1")
        );
        assert!(releases[0].well_formed());
    }

    #[test]
    fn the_hash_is_that_of_orca() {
        let root = std::env::temp_dir().join(format!("orcxide-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("b")).expect("directory");
        std::fs::create_dir_all(root.join(".git")).expect("directory");
        std::fs::write(root.join(".git/x"), "left out").expect("write");
        std::fs::write(root.join("b/c"), "two").expect("write");
        std::fs::write(root.join("a"), "one").expect("write");
        // As `hashPluginTree` of Orca frames them, computed apart.
        assert_eq!(
            content_hash(&root).expect("hash"),
            "84c0e7dbedde65a9d740c145d83a781dedb57f057aa842c7ccfbff6afdee3d73"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
