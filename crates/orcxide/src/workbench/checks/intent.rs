// The steps, their order and what is said of them follow Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/right-sidebar/source-control/review/create-pr-intent-branch-prep.ts
//   src/renderer/src/components/right-sidebar/source-control/review/create-pr-intent-flow.ts
//   src/shared/source-control/decisions/source-control-create-review-intent.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Create pull request" with changes that are not committed: they are saved, staged and committed with a message
//! that is written for them, then the pull request is described and made.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_core::{commit, fast_forward, source, stage_all};

use crate::github::hosted::Provider;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::draft::Draft;
use crate::workbench::write::{Prepared, git};

/// Whether anything of the checkout of `directory` is not committed, new files too.
pub(super) fn uncommitted(directory: &Path) -> bool {
    git(directory, &["status", "--porcelain"]).is_some_and(|said| !said.is_empty())
}

/// What keeps the branch of `prepared` from being made ready by itself.
fn blocked(directory: &Path, prepared: &Prepared) -> Result<bool, String> {
    let Some(pull) = prepared.form().pull.as_ref() else {
        return Ok(false);
    };
    let review = if pull.provider == Provider::GitLab {
        tr("merge request")
    } else {
        tr("pull request")
    };
    if pull.head == pull.default_base {
        return Err(trf(
            "Cannot create a {} from the default branch.",
            &[review],
        ));
    }
    let stands = source(directory)
        .map_err(|_| tr("Could not refresh Source Control. Retry Create PR.").to_owned())?;
    if !stands.conflicts.is_empty() {
        return Err(trf("Resolve conflicts before creating a {}.", &[review]));
    }
    match stands.apart {
        // Bringing the two together would merge or rewrite, which is not done unasked.
        Some((ahead, behind)) if ahead > 0 && behind > 0 => {
            Err(tr("Sync this branch before creating a review.").to_owned())
        }
        Some((_, behind)) => Ok(behind > 0),
        None => Ok(false),
    }
}

/// The first line of what `git` said, without its marks.
fn summary(error: &str) -> String {
    let line = error
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    line.trim_start_matches("error:")
        .trim_start_matches("fatal:")
        .trim()
        .chars()
        .take(200)
        .collect()
}

/// Stage everything; whether anything is then to be committed.
fn stage_everything(directory: &Path) -> Result<bool, String> {
    stage_all(directory).map_err(|error| error.to_string())?;
    let stands = source(directory).map_err(|error| error.to_string())?;
    Ok(!stands.staged.is_empty())
}

/// Commit on `head`, which is still to be what is checked out.
fn commit_on(directory: &Path, head: &str, message: &str) -> Result<(), String> {
    let now = git(directory, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    if now.as_deref() != Some(head) {
        return Err(tr("Check out a branch first").to_owned());
    }
    commit(directory, message, false).map_err(|error| {
        // What a hook of the repository rewrote goes with the next try.
        let _ = stage_all(directory);
        trf(
            "Commit blocked: {} Fix the issue, then retry Create PR.",
            &[&summary(&error.to_string())],
        )
    })
}

impl Workbench {
    /// Commit what is not committed, and go on to make the pull request that `prepared` describes.
    pub(super) fn commit_then_create(
        &mut self,
        prepared: &Prepared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.checks.directory.clone();
        let behind = match blocked(&directory, prepared) {
            Ok(behind) => behind,
            Err(said) => return self.tell(said, cx),
        };
        let Some(head) = prepared.form().pull.as_ref().map(|pull| pull.head.clone()) else {
            return;
        };
        // The pull request is to hold the edits that are on the screen.
        let unsaved: Vec<_> = self
            .files
            .iter()
            .filter(|file| file.path.starts_with(&directory) && file.unsaved(cx))
            .map(|file| file.id)
            .collect();
        for id in unsaved {
            if !self.write_file(id, window, cx) {
                return self.tell(tr("The file wasn't saved. Try saving again."), cx);
            }
        }
        self.checks.preparing = Some(directory.clone());
        self.tell(
            tr(if behind {
                "Updating branch…"
            } else {
                "Preparing branch for review…"
            }),
            cx,
        );
        let here = directory.clone();
        let readying = cx.background_spawn(async move {
            if behind {
                fast_forward(&here).map_err(|_| {
                    tr("Could not update the remote branch. Retry Create PR.").to_owned()
                })?;
            }
            stage_everything(&here)
        });
        cx.spawn_in(window, async move |this, cx| {
            let staged = readying.await;
            let _ = this.update_in(cx, |this, window, cx| match staged {
                Ok(true) if this.checks.directory == directory => {
                    this.commit_staged(directory, head, window, cx);
                }
                staged => this.prepared(&directory, staged.map(drop), window, cx),
            });
        })
        .detach();
    }

    /// Commit what was staged, with the message of the commit field or one that is written for it.
    fn commit_staged(
        &mut self,
        directory: PathBuf,
        head: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let message = self.commit_message_for(&directory, cx);
        match &message {
            Ok(_) => self.tell(tr("Committing changes…"), cx),
            Err(Some(_)) => self.tell(tr("Generating commit message…"), cx),
            Err(None) => {}
        }
        cx.spawn_in(window, async move |this, cx| {
            let message = match message {
                Ok(message) => Ok(message),
                Err(None) => Err(tr(
                    "Add a commit message or configure Source Control AI settings.",
                )
                .to_owned()),
                Err(Some(drafting)) => drafting
                    .await
                    .ok()
                    .filter(|message| !message.trim().is_empty())
                    .ok_or_else(|| {
                        tr("Could not generate a commit message. Add one and retry.").to_owned()
                    }),
            };
            // Nothing is committed in a workspace that was turned away from.
            let here = this.read_with(cx, |this, _| this.checks.directory == directory);
            let done = match message {
                Ok(message) if here.unwrap_or(false) => {
                    let at = directory.clone();
                    cx.background_spawn(async move { commit_on(&at, &head, &message) })
                        .await
                }
                message => message.map(drop),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                // It has gone into the commit.
                if done.is_ok() && this.message_of(&directory, cx).is_some() {
                    this.set_message("", window, cx);
                }
                this.prepared(&directory, done, window, cx);
            });
        })
        .detach();
    }

    /// The branch of `directory` is ready, or why it is not is said.
    fn prepared(
        &mut self,
        directory: &Path,
        done: Result<(), String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.checks.preparing = None;
        if self.checks.directory != directory {
            return;
        }
        self.read_changes(window, cx);
        match done {
            Ok(()) => self.describe_and_create(window, cx),
            Err(said) => self.tell(said, cx),
        }
        cx.notify();
    }

    /// The message of the commit field of `directory`; else what is writing one; else nobody may write one.
    #[allow(clippy::type_complexity)]
    fn commit_message_for(
        &self,
        directory: &Path,
        cx: &Context<Self>,
    ) -> Result<String, Option<Task<Result<String, String>>>> {
        if let Some(message) = self.message_of(directory, cx) {
            return Ok(message);
        }
        let repository = self.sidebar.repository_holding(directory);
        if !self.ai.config.enabled_in(repository.as_deref()) {
            return Err(None);
        }
        Err(Some(self.ask_draft(
            directory.to_path_buf(),
            Draft::Commit,
            String::new(),
            cx,
        )))
    }

    /// Read the branch again after its commit, have the pull request described and make it.
    fn describe_and_create(&mut self, window: &Window, cx: &Context<Self>) {
        self.checks.preparing = Some(self.checks.directory.clone());
        let reading = self.read_new_pull(cx);
        let directory = self.checks.directory.clone();
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let shown = this.update_in(cx, |this, window, cx| {
                this.checks.preparing = None;
                if this.checks.directory != directory {
                    return None;
                }
                let prepared = match found {
                    Ok((prepared, _)) => prepared,
                    Err(error) => {
                        this.tell(crate::github::item::clean(&error), cx);
                        return None;
                    }
                };
                this.review.said = None;
                let form = this.fill_fields(prepared, window, cx);
                this.watch_base(&form, window, cx);
                this.checks.form = Some(form.clone());
                cx.notify();
                let repository = this.sidebar.repository_holding(&form.directory);
                if !this.ai.config.enabled_in(repository.as_deref()) {
                    this.ask_create_of(form, window, cx);
                    return None;
                }
                this.checks.preparing = Some(directory.clone());
                this.tell(tr("Drafting…"), cx);
                let title = this.written(&form.title_field(), cx);
                let body = this.written(&form.body_field(), cx);
                let drafting = this.ask_draft(
                    form.directory.clone(),
                    Draft::PullRequest,
                    title.clone(),
                    cx,
                );
                Some((form, title, body, drafting))
            });
            let Ok(Some((form, title, body, drafting))) = shown else {
                return;
            };
            let drafted = drafting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checks.preparing = None;
                if this.checks.directory != directory || this.checks.form.is_none() {
                    return;
                }
                match drafted {
                    Ok(text) => {
                        this.review.said = None;
                        this.take_draft(&form, &text, (&title, &body), window, cx);
                        this.ask_create_of(form, window, cx);
                    }
                    // The form stays, to be written by hand.
                    Err(problem) => this.tell(problem, cx),
                }
            });
        })
        .detach();
    }
}
