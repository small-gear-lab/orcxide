//! "Stats & Usage" of the settings: what Claude Code and Codex used, read from their transcripts.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028):
//! `src/renderer/src/components/stats/{StatsPane,UsageOverviewPane,UsageTrackingPaneShell,ClaudeUsagePane,CodexUsagePane,UsageBreakdownSection,UsageRecentSessionsTable,UsageDailyTokenChart}.tsx`,
//! `usage-formatters.ts` and `usage-overview-model.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod overview;
mod share;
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
    OpenCode,
    Muse,
    Grok,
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
    /// The picture to share, while its dialog is open.
    share: Option<share::Share>,
    /// What counts the work of the agents.
    pub(super) tally: super::tally::Tally,
}

const SOURCES: [Source; 4] = [
    Source::Claude,
    Source::Codex,
    Source::OpenCode,
    Source::Muse,
];

impl Workbench {
    pub const fn set_usage_history(&mut self, tracked: UsageHistoryConfig) {
        self.stats.tracked = tracked;
    }

    const fn tracked(&self, source: Source) -> bool {
        match source {
            Source::Claude => self.stats.tracked.claude,
            Source::Codex => self.stats.tracked.codex,
            Source::OpenCode => self.stats.tracked.opencode,
            Source::Muse => self.stats.tracked.muse,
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

    /// Where what a provider used is kept.
    fn usage_folders(&self, source: Source) -> Vec<PathBuf> {
        let provider = match source {
            Source::Claude => Provider::Claude,
            Source::Codex => Provider::Codex,
            Source::OpenCode => {
                let roots = self.session_roots.as_ref();
                // A database that `OPENCODE_DB` names stands for the directory, as in Orca.
                return roots
                    .map(|r| r.opencode_db.clone().unwrap_or_else(|| r.opencode.clone()))
                    .into_iter()
                    .collect();
            }
            Source::Muse => {
                let roots = self.session_roots.as_ref();
                return roots.map(|r| r.muse.clone()).into_iter().collect();
            }
        };
        let folders = self.account_folders(provider);
        folders.into_iter().map(|(_, folder)| folder).collect()
    }

    /// Reads the transcripts of the providers that are tracked, away from the window.
    pub(super) fn refresh_stats(&mut self, cx: &mut Context<Self>) {
        if self.stats.scanning {
            self.stats.again = true;
            return;
        }
        let tracked: Vec<(Source, Vec<PathBuf>)> = SOURCES
            .into_iter()
            .filter(|&source| self.tracked(source))
            .map(|source| (source, self.usage_folders(source)))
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
            Source::OpenCode => "usage_history.opencode",
            Source::Muse => "usage_history.muse",
        };
        self.put_setting(key, Some(on.into()), window, cx);
        self.refresh_stats(cx);
    }

    #[cfg(test)]
    pub(super) fn counted_turns(&self, source: Source) -> Option<usize> {
        self.stats.reports.get(&source).map(|r| r.summary.turns)
    }
}
