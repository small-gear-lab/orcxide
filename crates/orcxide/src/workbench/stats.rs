//! "Stats & Usage" of the settings: what Claude Code and Codex used, read from their transcripts.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028):
//! `src/renderer/src/components/stats/{StatsPane,UsageOverviewPane,UsageTrackingPaneShell,ClaudeUsagePane,CodexUsagePane,UsageBreakdownSection,UsageRecentSessionsTable,UsageDailyTokenChart}.tsx`,
//! `usage-formatters.ts` and `usage-overview-model.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod view;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::*;
use orcxide_core::usage_history::{Log, Query, Range, Report, Scope, Source, Worktree};

use super::Workbench;
use super::rates::Provider;
use crate::config::UsageHistoryConfig;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Overview,
    Claude,
    Codex,
}

#[derive(Default)]
pub(super) struct Stats {
    tracked: UsageHistoryConfig,
    log: Arc<Mutex<Log>>,
    tab: Tab,
    range: Range,
    scope: Scope,
    reports: BTreeMap<Source, Report>,
    /// When the transcripts were last read.
    updated: Option<jiff::ZonedDateTime>,
    scanning: bool,
    /// Something was asked for while the transcripts were being read.
    again: bool,
    /// What counts the work of the agents.
    pub(super) tally: super::tally::Tally,
}

const fn provider(source: Source) -> Provider {
    match source {
        Source::Claude => Provider::Claude,
        Source::Codex => Provider::Codex,
    }
}

impl Workbench {
    pub const fn set_usage_history(&mut self, tracked: UsageHistoryConfig) {
        self.stats.tracked = tracked;
    }

    const fn tracked(&self, source: Source) -> bool {
        match source {
            Source::Claude => self.stats.tracked.claude,
            Source::Codex => self.stats.tracked.codex,
        }
    }

    fn known_worktrees(&self) -> Vec<Worktree> {
        let checkouts = self.sidebar.projects.iter().flat_map(|p| &p.worktrees);
        checkouts
            .map(|w| Worktree {
                path: w.path.clone(),
                name: w.path.file_name().map_or_else(
                    || w.path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
            })
            .collect()
    }

    /// Reads the transcripts of the providers that are tracked, away from the window.
    pub(super) fn refresh_stats(&mut self, cx: &mut Context<Self>) {
        if self.stats.scanning {
            self.stats.again = true;
            return;
        }
        let tracked: Vec<(Source, Vec<PathBuf>)> = [Source::Claude, Source::Codex]
            .into_iter()
            .filter(|&source| self.tracked(source))
            .map(|source| {
                let folders = self.account_folders(provider(source));
                (source, folders.into_iter().map(|(_, f)| f).collect())
            })
            .collect();
        if tracked.is_empty() {
            self.stats.reports.clear();
            cx.notify();
            return;
        }
        let query = Query {
            range: self.stats.range,
            scope: self.stats.scope,
            worktrees: self.known_worktrees(),
            today: jiff::ZonedDateTime::now().date(),
            zone: jiff::tz::TimeZone::system(),
        };
        let log = Arc::clone(&self.stats.log);
        self.stats.scanning = true;
        let read = cx.background_spawn(async move {
            let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
            tracked
                .into_iter()
                .map(|(source, homes)| {
                    log.scan(source, &homes);
                    (source, log.report(source, &query))
                })
                .collect::<BTreeMap<_, _>>()
        });
        cx.spawn(async move |this, cx| {
            let reports = read.await;
            this.update(cx, |this, cx| {
                this.stats.reports = reports;
                this.stats.updated = Some(jiff::ZonedDateTime::now());
                this.stats.scanning = false;
                if std::mem::take(&mut this.stats.again) {
                    this.refresh_stats(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn set_stats_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.stats.tab = tab;
        cx.notify();
    }

    fn set_stats_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.stats.range = range;
        self.refresh_stats(cx);
    }

    fn set_stats_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.stats.scope = scope;
        self.refresh_stats(cx);
    }

    fn track_usage(
        &mut self,
        source: Source,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = match source {
            Source::Claude => "usage_history.claude",
            Source::Codex => "usage_history.codex",
        };
        self.put_setting(key, Some(on.into()), window, cx);
        self.refresh_stats(cx);
    }

    #[cfg(test)]
    pub(super) fn counted_turns(&self, source: Source) -> Option<usize> {
        self.stats.reports.get(&source).map(|r| r.summary.turns)
    }
}
