//! Counts what the agents of this window do into the file of "Stats & Usage".
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
//! `src/main/stats/{agent-session-transition-recorder,pr-refresh-stats-feed}.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::agent_stats::{self, Totals};

use super::Workbench;
use crate::layout::Id;

/// The file the counts are kept in, for every window. Nothing is counted without it.
#[derive(Debug, Clone)]
pub struct StatsFile(pub PathBuf);

impl Global for StatsFile {}

/// The agents that work now, by their panes, since when.
#[derive(Default)]
pub(super) struct Tally {
    working: HashMap<Id, Instant>,
}

fn record(cx: &App, change: impl FnOnce(&mut Totals)) {
    if let Some(StatsFile(file)) = cx.try_global::<StatsFile>()
        && let Err(error) = agent_stats::record(file, change)
    {
        eprintln!("orcxide: stats: {error}");
    }
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn milliseconds(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl Workbench {
    /// The totals that "Stats & Usage" shows; none when nothing is counted.
    pub(super) fn totals(cx: &App) -> Option<Totals> {
        cx.try_global::<StatsFile>()
            .map(|StatsFile(file)| Totals::read(file))
    }

    /// An agent began to work in a pane, or left that. A status that was brought back does not count as beginning.
    pub(super) fn count_work(&mut self, edges: Vec<(Id, bool)>, cx: &App) {
        for (pane, began) in edges {
            if !began {
                self.count_rest(pane, cx);
            } else if let Entry::Vacant(free) = self.stats.tally.working.entry(pane) {
                free.insert(Instant::now());
                record(cx, |totals| totals.agent_started(now()));
            }
        }
        let gone: Vec<Id> = self.stats.tally.working.keys().copied().collect();
        for pane in gone {
            if !self.panes.contains_key(&pane) {
                self.count_rest(pane, cx);
            }
        }
    }

    fn count_rest(&mut self, pane: Id, cx: &App) {
        if let Some(since) = self.stats.tally.working.remove(&pane) {
            record(cx, |totals| totals.agent_worked(milliseconds(since)));
        }
    }

    /// Count the time of those still at work, as the window goes.
    pub(super) fn count_all_rest(&mut self, cx: &App) {
        let panes: Vec<Id> = self.stats.tally.working.keys().copied().collect();
        for pane in panes {
            self.count_rest(pane, cx);
        }
    }

    /// Count the pull requests that are seen for the first time.
    pub(super) fn count_pulls<'a>(addresses: impl Iterator<Item = &'a str>, cx: &App) {
        record(cx, |totals| {
            let at = now();
            for address in addresses {
                totals.pull_request(address, at);
            }
        });
    }
}
