// The setting that keeps a fork up to date, what it says of a sync, and when it syncs by itself follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/settings/repository/source-control/RepositoryForkSyncSection.tsx
//   src/renderer/src/store/repos/safe-auto-fork-sync.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Keep fork up to date" of a project that is a clone of a fork.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{ForkBlocked, ForkSync, ForkSyncMode, sync_fork};

use super::super::Workbench;
use super::super::dialog::button;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// How long a fork is left alone after it was synced by itself.
const COOLDOWN: Duration = Duration::from_mins(10);

const MODES: [(ForkSyncMode, &str, &str); 3] = [
    (ForkSyncMode::Ask, "fork-ask", "Ask"),
    (ForkSyncMode::SafeAuto, "fork-safe-auto", "Safe auto"),
    (ForkSyncMode::Off, "fork-off", "Off"),
];

pub(in crate::workbench) struct Card {
    pub(super) mode: ForkSyncMode,
    syncing: bool,
    said: Option<String>,
}

impl Card {
    pub(super) const fn new(mode: ForkSyncMode) -> Self {
        Self {
            mode,
            syncing: false,
            said: None,
        }
    }
}

fn told(result: &Result<ForkSync, String>) -> String {
    let (title, said) = match result {
        Ok(ForkSync::Synced { branch, behind: 1 }) => (
            tr("Fork updated"),
            trf("Fast-forwarded {} by 1 commit.", &[branch]),
        ),
        Ok(ForkSync::Synced { branch, behind }) => (
            tr("Fork updated"),
            trf(
                "Fast-forwarded {} by {} commits.",
                &[branch, &behind.to_string()],
            ),
        ),
        Ok(ForkSync::UpToDate { branch }) => (
            tr("Fork already up to date"),
            trf("{} already matches upstream.", &[branch]),
        ),
        Ok(ForkSync::Blocked(why)) => {
            let why = match why {
                ForkBlocked::MissingOrigin => "origin remote is missing.",
                ForkBlocked::MissingUpstream => "upstream remote is missing.",
                ForkBlocked::MissingUpstreamBranch => {
                    "upstream default branch could not be resolved."
                }
                ForkBlocked::MissingOriginBranch => {
                    "origin does not have the upstream default branch."
                }
                ForkBlocked::Diverged => "origin has commits that are not in upstream.",
            };
            (tr("Fork sync skipped"), tr(why).to_owned())
        }
        Err(error) => (tr("Fork sync failed"), error.clone()),
    };
    format!("{title}: {said}")
}

impl Workbench {
    fn choose_fork_mode(
        &mut self,
        repository: &Path,
        mode: ForkSyncMode,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        settings.fork_sync = mode;
        if let Some(card) = self.project_form.as_mut().and_then(|f| f.fork.as_mut()) {
            card.mode = mode;
        }
        let change = Change::Configure {
            repository: repository.to_owned(),
            name,
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
        // Said at once whether it can be done, as in Orca.
        if mode == ForkSyncMode::SafeAuto {
            self.sync_fork_now(repository.to_owned(), cx);
        }
    }

    fn sync_fork_now(&mut self, repository: PathBuf, cx: &mut Context<Self>) {
        let card = self
            .project_form
            .as_mut()
            .filter(|form| form.repository == repository)
            .and_then(|form| form.fork.as_mut());
        if let Some(card) = card {
            if card.syncing {
                return;
            }
            card.syncing = true;
        }
        self.sidebar
            .fork_syncs
            .insert(repository.clone(), Instant::now());
        let of = repository.clone();
        let synced =
            cx.background_spawn(async move { sync_fork(&of).map_err(|error| error.to_string()) });
        cx.spawn(async move |this, cx| {
            let result = synced.await;
            let _ = this.update(cx, |this, cx| {
                let form = this.project_form.as_mut();
                let form = form.filter(|form| form.repository == repository);
                if let Some(card) = form.and_then(|form| form.fork.as_mut()) {
                    card.syncing = false;
                    card.said = Some(told(&result));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Sync the forks that are kept up to date by themselves; what goes wrong is told by "Sync now".
    pub(in crate::workbench) fn sync_safe_forks(&mut self, cx: &mut Context<Self>) {
        let due: Vec<PathBuf> = self
            .sidebar
            .projects
            .iter()
            .filter(|project| !project.repository.folder)
            .filter(|project| project.repository.settings.fork_sync == ForkSyncMode::SafeAuto)
            .map(|project| project.repository.path.clone())
            .filter(|path| {
                let last = self.sidebar.fork_syncs.get(path);
                last.is_none_or(|last| last.elapsed() >= COOLDOWN)
            })
            .collect();
        for repository in due {
            self.sync_fork_now(repository, cx);
        }
    }

    pub(super) fn fork_section(card: &Card, repository: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let modes = MODES.iter().map(|&(mode, id, label)| {
            let of = repository.to_owned();
            button(id, tr(label), mode == card.mode, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_fork_mode(&of, mode, window, cx);
                }))
        });
        let of = repository.to_owned();
        let label = if card.syncing {
            tr("Syncing")
        } else {
            tr("Sync now")
        };
        let now = button("fork-sync", label, false, cx)
            .debug_selector(|| "fork-sync".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| this.sync_fork_now(of.clone(), cx)));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Keep fork up to date")),
            )
            .child(div().text_color(muted).child(tr(
                "Fast-forward the fork’s default branch from upstream unless it has local-only commits or conflicts.",
            )))
            .child(div().flex().gap_2().children(modes).child(now))
            .children(card.said.clone().map(|said| {
                div().debug_selector(|| "fork-said".to_owned()).child(said)
            }))
    }
}
