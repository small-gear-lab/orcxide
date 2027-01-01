//! `browser snapshot` and what narrows it: what can be pressed only, how deep, under which element, with the addresses
//! of links, or what changed since the snapshot before.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6, the flags and what they mean:
//! `src/cli/specs/browser-basic.ts`, `src/main/browser/agent-browser/protocol/agent-browser-snapshot-arguments.ts` and
//! `src/main/browser/agent-browser/observation/agent-browser-snapshot-dom-fallback-script.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Call, Failure, Reply, browser, failed, kagi, reply, screenshots, title_and_url};
use crate::browser::SNAPSHOT_WITH;

/// Beyond this many lines the two are not compared, and the whole is said again.
const MOST_COMPARED: usize = 3000;

/// What the next `--delta` of a page is compared with.
#[derive(Debug, Serialize, Deserialize)]
struct Baseline {
    url: String,
    how: String,
    lines: Vec<String>,
}

pub(super) fn snapshot(call: &Call) -> Result<Reply, Failure> {
    let (delta, full) = (call.has("delta"), call.has("full"));
    if delta && full {
        return Err(Failure::argument("Pass --delta or --full, not both."));
    }
    let depth = call.positive("depth")?;
    let how = json!({
        "interactive": call.has("interactive"),
        "depth": depth,
        "selector": call.optional("selector"),
        "urls": call.has("urls"),
    })
    .to_string();
    let mut session = browser(call)?;
    let script = format!("{SNAPSHOT_WITH}({how})");
    let listed = session.evaluate(&script).map_err(failed)?;
    let Some(listed) = listed.as_str() else {
        return Err(Failure::new(
            "browser_element_not_found",
            "No element matches --selector.",
        ));
    };
    let listed = kagi::redacted_snapshot(listed);
    let (title, url) = title_and_url(&mut session)?;
    let page = session.shown();
    let file = screenshots()?.join(format!("snapshot-{page}.json"));
    let now = Baseline {
        url: url.clone(),
        how,
        lines: listed.lines().map(str::to_owned).collect(),
    };
    let before: Option<Baseline> = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let changes = before
        .filter(|before| delta && before.url == now.url && before.how == now.how)
        .and_then(|before| changes(&before.lines, &now.lines));
    keep(&file, &now)?;
    let shown = changes.as_ref().map_or(&listed, |changes| changes);
    Ok(reply(
        json!({"browserPageId": page, "title": title, "url": url, "snapshot": shown, "delta": changes.is_some()}),
        format!("page: {page}\n{shown}"),
    ))
}

/// Keep what was listed where only the user can read it.
fn keep(file: &Path, baseline: &Baseline) -> Result<(), Failure> {
    let bytes = serde_json::to_vec(baseline).map_err(|error| failed(error.to_string()))?;
    file.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| {
            fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(file)?
                .write_all(&bytes)
        })
        .map_err(|error| Failure::runtime(format!("{}: {error}", file.display())))
}

/// The lines that went (`-`) and came (`+`) between the two. Nothing when so much changed that the whole says it
/// better.
fn changes(before: &[String], now: &[String]) -> Option<String> {
    if before.len() > MOST_COMPARED || now.len() > MOST_COMPARED {
        return None;
    }
    // The length of what the rest of the two have in common, from each pair of places.
    let width = now.len() + 1;
    let mut common = vec![0_usize; (before.len() + 1) * width];
    for (old, line) in before.iter().enumerate().rev() {
        for new in (0..now.len()).rev() {
            common[old * width + new] = if *line == now[new] {
                common[(old + 1) * width + new + 1] + 1
            } else {
                common[(old + 1) * width + new].max(common[old * width + new + 1])
            };
        }
    }
    let (mut old, mut new, mut count) = (0, 0, 0);
    let mut said = String::new();
    while old < before.len() || new < now.len() {
        if old < before.len() && new < now.len() && before[old] == now[new] {
            old += 1;
            new += 1;
            continue;
        }
        let gone = new == now.len()
            || (old < before.len()
                && common[(old + 1) * width + new] >= common[old * width + new + 1]);
        if gone {
            let _ = writeln!(said, "- {}", before[old]);
            old += 1;
        } else {
            let _ = writeln!(said, "+ {}", now[new]);
            new += 1;
        }
        count += 1;
    }
    if count == 0 {
        return Some("No changes since the snapshot before.".to_owned());
    }
    (count <= now.len() / 2).then(|| said.trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::changes;

    fn lines(of: &str) -> Vec<String> {
        of.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn only_what_changed_is_said_unless_most_did() {
        let before = lines("a b c d e f");
        assert_eq!(
            changes(&before, &lines("a b x d e f g")).as_deref(),
            Some("- c\n+ x\n+ g")
        );
        assert_eq!(
            changes(&before, &before).as_deref(),
            Some("No changes since the snapshot before.")
        );
        assert_eq!(changes(&before, &lines("u v w x y z")), None);
    }
}
