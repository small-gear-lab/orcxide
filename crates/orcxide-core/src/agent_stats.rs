//! What the agents did over time: how many were started, how long they worked, and the pull requests that were made.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
//! `src/main/stats/{collector,types}.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// As many addresses of counted pull requests are kept; the count stays when old ones are dropped.
const MOST_COUNTED: usize = 2_000;

/// The totals, as the file keeps them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Totals {
    pub total_agents_spawned: u64,
    #[serde(rename = "totalPRsCreated")]
    pub total_prs_created: u64,
    pub total_agent_time_ms: u64,
    #[serde(rename = "countedPRs")]
    counted_prs: Vec<String>,
    /// Milliseconds since 1970.
    pub first_event_at: Option<i64>,
}

impl Totals {
    /// What is in `file`; nothing when there is none, or it is not what was written.
    #[must_use]
    pub fn read(file: &Path) -> Self {
        std::fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn since(&mut self, at: i64) {
        self.first_event_at.get_or_insert(at);
    }

    pub fn agent_started(&mut self, at: i64) {
        self.since(at);
        self.total_agents_spawned += 1;
    }

    pub const fn agent_worked(&mut self, milliseconds: u64) {
        self.total_agent_time_ms = self.total_agent_time_ms.saturating_add(milliseconds);
    }

    /// Counts the pull request at `address`, unless it was counted before. Whether it was counted now.
    pub fn pull_request(&mut self, address: &str, at: i64) -> bool {
        if self.counted_prs.iter().any(|counted| counted == address) {
            return false;
        }
        self.since(at);
        self.total_prs_created += 1;
        self.counted_prs.push(address.to_owned());
        let over = self.counted_prs.len().saturating_sub(MOST_COUNTED);
        self.counted_prs.drain(..over);
        true
    }
}

/// Change what `file` keeps. Read and written at once, as each window records on its own.
///
/// # Errors
///
/// When the file cannot be written.
pub fn record(file: &Path, change: impl FnOnce(&mut Totals)) -> io::Result<()> {
    let mut totals = Totals::read(file);
    let before = totals.clone();
    change(&mut totals);
    if totals == before {
        return Ok(());
    }
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let beside = file.with_extension("new");
    std::fs::write(&beside, serde_json::to_vec(&totals)?)?;
    std::fs::rename(beside, file)
}

#[cfg(test)]
mod tests {
    use super::{MOST_COUNTED, Totals, record};

    #[test]
    fn what_happens_is_added_up_and_kept() {
        let folder = std::env::temp_dir().join(format!("orcxide-stats-{}", std::process::id()));
        let file = folder.join("stats.json");
        record(&file, |totals| totals.agent_started(5)).expect("kept");
        record(&file, |totals| totals.agent_worked(90_000)).expect("kept");
        record(&file, |totals| {
            assert!(totals.pull_request("https://host/pull/1", 9));
            assert!(!totals.pull_request("https://host/pull/1", 10));
        })
        .expect("kept");
        let totals = Totals::read(&file);
        assert_eq!(totals.total_agents_spawned, 1);
        assert_eq!(totals.total_agent_time_ms, 90_000);
        assert_eq!(totals.total_prs_created, 1);
        assert_eq!(totals.first_event_at, Some(5));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn old_addresses_are_dropped_and_the_count_stays() {
        let mut totals = Totals::default();
        for number in 0..=MOST_COUNTED {
            totals.pull_request(&number.to_string(), 1);
        }
        assert_eq!(totals.total_prs_created, MOST_COUNTED as u64 + 1);
        assert!(totals.pull_request("0", 1), "the oldest was forgotten");
    }
}
