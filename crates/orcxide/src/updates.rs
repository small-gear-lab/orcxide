// How often a newer release is looked for, and what is said of the answer, follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/updater/lifecycle/updater-state.ts
//   src/renderer/src/components/settings/updates/UpdateStatusRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether a newer release is published, and getting its program when the user asks for it.
//!
//! A release that can be installed from the window has two assets: `orcxide-<version>-<arch>-linux.tar.gz`, which
//! holds `orcxide` and what stands beside it at its top, and the same name with `.sha256`, as `sha256sum` writes it.

use crate::i18n::tr;
use sha2::{Digest as _, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
#[cfg(test)]
use std::io::{BufRead as _, BufReader, Write as _};
#[cfg(test)]
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Where the newest release is told of.
const FEED: &str = "https://api.github.com/repos/small-gear-lab/orcxide/releases/latest";
/// Another place to ask, for trying the check without the real one.
const FEED_VARIABLE: &str = "ORCXIDE_RELEASE_FEED";
/// The version that runs.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Between two checks that are not asked for.
pub const INTERVAL: Duration = Duration::from_hours(24);
/// Until the next one after a check that failed.
pub const RETRY: Duration = Duration::from_hours(1);

pub fn feed() -> String {
    std::env::var(FEED_VARIABLE).unwrap_or_else(|_| FEED.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// The page with its notes.
    pub page: String,
    /// What can be installed of it on this machine.
    pub package: Option<Package>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub archive: String,
    pub checksum: String,
}

/// The assets of the release `version` for this machine, where it has both.
fn package(release: &serde_json::Value, version: &str) -> Option<Package> {
    let archive = format!("orcxide-{version}-{}-linux.tar.gz", std::env::consts::ARCH);
    let address = |name: &str| {
        let assets = release.get("assets")?.as_array()?;
        let asset = assets.iter().find(|asset| asset["name"] == name)?;
        let address = asset["browser_download_url"].as_str()?;
        address.starts_with("https://").then(|| address.to_owned())
    };
    Some(Package {
        archive: address(&archive)?,
        checksum: address(&format!("{archive}.sha256"))?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    UpToDate,
    Newer(Release),
    /// There is no release at all.
    NoRelease,
}

/// The numbers of a version, and whether it is a finished one, which comes after those that are not.
pub fn order(version: &str) -> Option<(Vec<u64>, bool)> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.split('+').next().unwrap_or(version);
    let (numbers, before) = version
        .split_once('-')
        .map_or((version, false), |(numbers, _)| (numbers, true));
    let numbers: Option<Vec<u64>> = numbers.split('.').map(|part| part.parse().ok()).collect();
    Some((numbers?, !before))
}

/// What the feed said, for the version `running`.
fn read(body: &str, running: &str) -> Result<Answer, String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str);
    let (Some(tag), Some(page)) = (text("tag_name"), text("html_url")) else {
        return Err(tr("no release in the answer").to_owned());
    };
    let (Some(theirs), Some(ours)) = (order(tag), order(running)) else {
        return Err(format!("not a version: {tag}"));
    };
    // The page is opened in a browser, so it is nothing but a page.
    if !page.starts_with("https://") {
        return Err(format!("not a page: {page}"));
    }
    Ok(if theirs > ours {
        let version = tag.strip_prefix('v').unwrap_or(tag);
        Answer::Newer(Release {
            version: version.to_owned(),
            page: page.to_owned(),
            package: package(&value, version),
        })
    } else {
        Answer::UpToDate
    })
}

/// Ask `feed` with `curl`.
pub fn check(curl: &str, feed: &str, running: &str) -> Result<Answer, String> {
    let output = Command::new(curl)
        .args(["--silent", "--show-error", "--location", "--max-time", "20"])
        .args(["--header", "Accept: application/vnd.github+json"])
        .args(["--user-agent", "orcxide", "--write-out", "\n%{http_code}"])
        .arg("--")
        .arg(feed)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{curl}: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let said = String::from_utf8_lossy(&output.stdout);
    let (body, status) = said.rsplit_once('\n').unwrap_or_default();
    match status {
        "200" => read(body, running),
        "404" => Ok(Answer::NoRelease),
        status => Err(format!("HTTP {status}")),
    }
}

/// Download `address` to `to` with `curl`, over HTTPS alone.
fn download(curl: &str, address: &str, to: &Path) -> Result<(), String> {
    let output = Command::new(curl)
        .args(["--silent", "--show-error", "--location", "--fail"])
        .args(["--proto", "=https", "--max-time", "900"])
        .args(["--user-agent", "orcxide", "--output"])
        .arg(to)
        .arg("--")
        .arg(address)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{curl}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn digest(file: &Path) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut open = fs::File::open(file)?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match open.read(&mut buffer)? {
            0 => break,
            read => hash.update(&buffer[..read]),
        }
    }
    Ok(hash.finalize().iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

/// Download `package` into `folder`, which is emptied first, check it and unpack it. The path of its program.
///
/// # Errors
///
/// When it cannot be downloaded, is not what its checksum says, or has no program.
pub fn fetch(curl: &str, package: &Package, folder: &Path) -> Result<PathBuf, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", folder.display());
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(failed(error)),
        _ => {}
    }
    let unpacked = folder.join("unpacked");
    fs::create_dir_all(&unpacked).map_err(failed)?;
    let archive = folder.join("package.tar.gz");
    let checksum = folder.join("package.sha256");
    download(curl, &package.checksum, &checksum)?;
    download(curl, &package.archive, &archive)?;
    let said = fs::read_to_string(&checksum).map_err(failed)?;
    let wanted = said.split_whitespace().next().unwrap_or_default();
    if !digest(&archive)
        .map_err(failed)?
        .eq_ignore_ascii_case(wanted)
    {
        return Err(tr("The download does not match its checksum.").to_owned());
    }
    let output = Command::new("tar")
        .arg("--no-same-owner")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&unpacked)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("tar: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let program = unpacked.join("orcxide");
    // Not a link that leads out of the folder.
    if !fs::symlink_metadata(&program).is_ok_and(|found| found.is_file()) {
        return Err(tr("The download has no orcxide in it.").to_owned());
    }
    Ok(program)
}

/// Stands in for the server of releases: it answers once with `status` and `body`.
#[cfg(test)]
pub fn serve(status: &'static str, body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let at = listener.local_addr().expect("address");
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let mut lines = BufReader::new(stream.try_clone().expect("clone")).lines();
        while lines
            .next()
            .is_some_and(|line| !line.expect("read").is_empty())
        {}
        let length = body.len();
        write!(
            &stream,
            "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        )
        .expect("answer");
    });
    format!("http://{at}/latest")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_release_is_told_and_nothing_else() {
        const BODY: &str = r#"{"tag_name":"v0.2.0","html_url":"https://example.invalid/v0.2.0"}"#;
        let answer = check("curl", &serve("200 OK", BODY), "0.1.0").expect("answer");
        let release = Release {
            version: "0.2.0".to_owned(),
            page: "https://example.invalid/v0.2.0".to_owned(),
            package: None,
        };
        assert_eq!(answer, Answer::Newer(release));
        let same = check("curl", &serve("200 OK", BODY), "0.2.0");
        assert_eq!(same, Ok(Answer::UpToDate));
        let none = check("curl", &serve("404 Not Found", "{}"), "0.1.0");
        assert_eq!(none, Ok(Answer::NoRelease));
        let failed = check("curl", &serve("500 Oh", ""), "0.1.0");
        assert_eq!(failed, Err("HTTP 500".to_owned()));
    }

    #[test]
    fn the_package_of_a_release_is_that_of_this_machine_with_its_checksum() {
        let name = format!("orcxide-0.2.0-{}-linux.tar.gz", std::env::consts::ARCH);
        let asset = |name: &str, address: &str| serde_json::json!({"name": name, "browser_download_url": address});
        let sum = format!("{name}.sha256");
        let release = serde_json::json!({"assets": [
            asset("orcxide-0.2.0-other-linux.tar.gz", "https://example.invalid/other"),
            asset(&name, "https://example.invalid/a"),
            asset(&sum, "https://example.invalid/s"),
        ]});
        let found = Package {
            archive: "https://example.invalid/a".to_owned(),
            checksum: "https://example.invalid/s".to_owned(),
        };
        assert_eq!(package(&release, "0.2.0"), Some(found));
        let alone = serde_json::json!({"assets": [asset(&name, "https://example.invalid/a")]});
        assert_eq!(package(&alone, "0.2.0"), None);
        let plain = serde_json::json!({"assets": [
            asset(&name, "file:///etc/passwd"),
            asset(&sum, "https://example.invalid/s"),
        ]});
        assert_eq!(package(&plain, "0.2.0"), None);
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        assert!(order("v0.10.0") > order("0.9.1"));
        assert!(order("1.0.0") > order("1.0.0-rc.1"));
        assert_eq!(order("next"), None);
        let file = r#"{"tag_name":"v9","html_url":"file:///etc/passwd"}"#;
        assert!(read(file, "0.1.0").is_err());
    }
}
