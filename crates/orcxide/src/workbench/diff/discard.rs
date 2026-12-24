// The questions follow Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/renderer/src/components/right-sidebar/source-control/commit/discard-confirmation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Asking before uncommitted changes are thrown away, and doing it.

use std::path::Path;

use gpui_kit::*;
use orcxide_core::{Discard, discard, discard_plan};

use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::file_name;

impl Workbench {
    /// Find what discarding the changes of `only`, or of every file, would lose, and ask with that named.
    pub(in crate::workbench) fn ask_discard(
        &self,
        only: Option<String>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let directory = self.diff.directory.clone();
        let looking = cx.background_spawn({
            let (directory, only) = (directory.clone(), only.clone());
            async move { discard_plan(&directory, only.as_deref()) }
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
        only: Option<&str>,
        plan: Discard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = only.map_or_else(
            || tr("Discard all changes?").to_owned(),
            |path| trf("Discard changes to “{}”?", &[&file_name(Path::new(path))]),
        );
        let mut lines = listed("Uncommitted changes that will be lost: {}", &plan.restored);
        let deleted: Vec<String> = plan.added.iter().chain(&plan.untracked).cloned().collect();
        lines.extend(listed("Files that will be deleted: {}", &deleted));
        for file in self.unsaved_files(cx) {
            if plan.paths().any(|path| plan.top.join(path) == file) {
                lines.push(Line::Warning(trf(
                    "Unsaved changes of {} will be lost",
                    &[&file_name(&file)],
                )));
            }
        }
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
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn discard_changes(plan: Discard, window: &Window, cx: &Context<Self>) {
        let discarding = cx.background_spawn(async move { (discard(&plan), plan) });
        cx.spawn_in(window, async move |this, cx| {
            let (done, plan) = discarding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.diff.problem = done.as_ref().err().map(|e| e.to_string().into());
                if done.is_ok() {
                    this.follow_discard(&plan, window, cx);
                }
                this.read_changes(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The editors show what is on disk now, and those whose file is gone are closed.
    fn follow_discard(&mut self, plan: &Discard, window: &mut Window, cx: &mut Context<Self>) {
        let discarded: Vec<_> = self
            .files
            .iter()
            .filter(|file| plan.paths().any(|path| plan.top.join(path) == file.path))
            .map(|file| (file.id, file.path.symlink_metadata().is_ok()))
            .collect();
        for (id, there) in discarded {
            if there {
                self.reload_file(id, window, cx);
            } else {
                self.drop_files(|file| file.id == id, cx);
            }
        }
        self.focus_active(window, cx);
    }
}
