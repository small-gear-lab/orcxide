// How often a newer release is looked for, and what is said of the answer, follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/updater/lifecycle/updater-state.ts
//   src/renderer/src/components/settings/updates/UpdateStatusRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether a newer release is published. It is only asked: nothing is downloaded or installed.

use crate::i18n::tr;
#[cfg(test)]
use std::io::{BufRead as _, BufReader, Write as _};
#[cfg(test)]
use std::net::TcpListener;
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
        Answer::Newer(Release {
            version: tag.strip_prefix('v').unwrap_or(tag).to_owned(),
            page: page.to_owned(),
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
    fn versions_are_compared_by_their_numbers() {
        assert!(order("v0.10.0") > order("0.9.1"));
        assert!(order("1.0.0") > order("1.0.0-rc.1"));
        assert_eq!(order("next"), None);
        let file = r#"{"tag_name":"v9","html_url":"file:///etc/passwd"}"#;
        assert!(read(file, "0.1.0").is_err());
    }
}
