// The questions follow Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/right-sidebar/source-control/commit/discard-confirmation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before uncommitted changes are thrown away, and doing it.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_core::{Discard, discard, discard_plan, discard_unstaged_plan};

use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::file_name;

impl Workbench {
    /// Find what discarding the changes of `only`, or of every file, would lose, and ask with that named.
    pub(in crate::workbench) fn ask_discard(
        &self,
        only: Option<Vec<String>>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.ask_discard_of(only, false, window, cx);
    }

    /// The same for the rows of `only` under "Changes": what is staged stays.
    pub(in crate::workbench) fn ask_discard_unstaged(
        &self,
        only: Vec<String>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.ask_discard_of(Some(only), true, window, cx);
    }

    fn ask_discard_of(
        &self,
        only: Option<Vec<String>>,
        keeps_staged: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let directory = self.diff.directory.clone();
        let looking = cx.background_spawn({
            let (directory, only) = (directory.clone(), only.clone());
            async move {
                match only {
                    Some(only) if keeps_staged => discard_unstaged_plan(&directory, &only),
                    only => discard_plan(&directory, only.as_deref()),
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Something else may have been asked, or another workspace shown, in the meantime.
                if this.confirmation.is_some() || this.diff.directory != directory {
                    return;
                }
                match found {
                    Ok(plan) if plan.is_empty() => {
                        this.diff.problem = (!plan.kept.is_empty())
                            .then(|| trf("Left as they are: {}", &[&plan.kept.join(", ")]).into());
                        this.read_changes(window, cx);
                        cx.notify();
                    }
                    Ok(plan) => this.confirm_discard(only.as_deref(), plan, window, cx),
                    Err(error) => {
                        this.diff.problem = Some(error.to_string().into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn confirm_discard(
        &mut self,
        only: Option<&[String]>,
        plan: Discard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match only {
            None => tr("Discard all changes?").to_owned(),
            Some([path]) => trf("Discard changes to “{}”?", &[&file_name(Path::new(path))]),
            Some(paths) => trf("Discard changes to {} files?", &[&paths.len().to_string()]),
        };
        let mut lines = listed("Uncommitted changes that will be lost: {}", &plan.restored);
        let deleted: Vec<String> = plan.added.iter().chain(&plan.untracked).cloned().collect();
        lines.extend(listed("Files that will be deleted: {}", &deleted));
        for root in &plan.restored {
            let prefix = format!("{root}/");
            let within: Vec<&str> = (plan.inside.iter())
                .filter(|path| path.starts_with(&prefix))
                .map(String::as_str)
                .collect();
            if !within.is_empty() {
                lines.push(Line::Text(trf(
                    "Changes inside {} that will be lost: {}",
                    &[root, &within.join(", ")],
                )));
            }
        }
        // Such a file has a row under "Changes" too, where one may think that only what is not staged goes.
        let source = &self.diff.source;
        let partly: Vec<String> = (plan.paths())
            .filter(|path| source.staged.contains(path) && source.unstaged.contains(path))
            .filter(|_| !plan.keeps_staged)
            .cloned()
            .collect();
        lines.extend(listed(
            "Staged changes of these files are lost too: {}",
            &partly,
        ));
        if plan.keeps_staged && plan.paths().any(|path| source.staged.contains(path)) {
            lines.push(Line::Text(tr("Staged changes are kept.").to_owned()));
        }
        let paths: Vec<PathBuf> = plan.paths().map(|path| plan.top.join(path)).collect();
        lines.extend(self.unsaved_among(&paths, cx));
        if !plan.kept.is_empty() {
            lines.push(Line::Text(trf(
                "Left as they are: {}",
                &[&plan.kept.join(", ")],
            )));
        }
        lines.push(Line::Text(tr("This cannot be undone.").to_owned()));
        let label = if only.is_some() {
            "Discard"
        } else {
            "Discard all"
        };
        let choice = Choice::new("discard", label, true, move |_, window, cx| {
            Self::discard_changes(plan.clone(), window, cx);
        });
        let ticket = self.next_id();
        // Orca gives the button that discards the focus.
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx).answer_first();
        self.ask_confirmation(confirmation, window, cx);
    }

    fn discard_changes(plan: Discard, window: &Window, cx: &Context<Self>) {
        let discarding = cx.background_spawn(async move { (discard(&plan), plan) });
        cx.spawn_in(window, async move |this, cx| {
            let (done, plan) = discarding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.diff.problem = done.as_ref().err().map(|e| e.to_string().into());
                if done.is_ok() {
                    let paths: Vec<PathBuf> =
                        plan.paths().map(|path| plan.top.join(path)).collect();
                    this.follow_changes(&paths, window, cx);
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
