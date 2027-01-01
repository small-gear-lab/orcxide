// What is said of the base of a new workspace follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/store/slices/worktrees/create/stale-base-fetch-copy.ts
//   src/renderer/src/store/slices/worktrees/create/stale-base-fetch-toast.tsx
//   src/renderer/src/components/sidebar/workspace-creation/base-ref-update/WorktreeBaseFallbackDialogSurface.tsx
// for a local base with commits of its own (commit 1cabaf6c6):
//   src/renderer/src/components/sidebar/workspace-creation/base-ref-update/local-base-ref-local-only-copy.ts
//   src/renderer/src/components/sidebar/workspace-creation/base-ref-update/local-base-ref-local-only-phases.tsx
// and, for a history that is only partly here (commit ff0a65441):
//   src/renderer/src/store/slices/worktrees/create/local-base-ref-refresh-toast.tsx
// and "Keep main up to date?" (commit 219953a35e):
//   src/renderer/src/components/sidebar/workspace-creation/base-ref-update/local-base-ref-suggestion-toast.tsx
//   src/renderer/src/components/sidebar/workspace-creation/base-ref-update/created-worktree-base-ref-notices.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A local base with commits of its own has a card too, with "Sync" and "Undo".
//!
//! A new workspace that may be behind its base: the card when the base could not be fetched, with "Try again", the
//! card when only part of the history is here to update the local base by, with "Download", and the dialog when a
//! local branch had to stand in for the base.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Ahead, BaseNotice, Behind, Cause, NotMoved, Retried, behind_local_base, retry_base,
    sync_local_base, undo_local_base_sync,
};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use crate::education::BaseSuggestion;
use crate::i18n::{tr, trf};

/// What the dialog of a local base says.
const LOCAL_BASE: &str = "The remote-tracking ref \"{}\" was unavailable, so orcxide used local \"{}\" instead. This workspace may not include the latest remote changes.";

/// What gets the rest of a history that is only partly here.
const UNSHALLOW: &str = "git fetch --unshallow origin";

/// What is said of one workspace.
pub(super) struct BaseCard {
    /// The workspace; none for one on a host, where nothing is tried again.
    worktree: Option<PathBuf>,
    said: Said,
}

enum Said {
    Told(BaseNotice),
    Retrying(BaseNotice),
    Updated(String),
    NotMoved(String),
    /// The local base is behind, and it is not kept up to date.
    Suggest(Behind),
    /// It is from now on, as was just chosen.
    SyncOn(String),
    /// The commits of the local base are on `backup`, and the base is where `origin` has it.
    Synced {
        ahead: Ahead,
        backup: String,
    },
    Restored {
        branch: String,
        backup: String,
    },
    /// "Sync" or "Undo" did not move the branch.
    Refused {
        title: String,
        reason: String,
    },
}

fn refused(why: &NotMoved, branch: &str) -> String {
    match why {
        NotMoved::Changed => trf("Local {} changed since this check.", &[branch]),
        NotMoved::CheckedOut => trf("{} is checked out now.", &[branch]),
        NotMoved::Git(said) => said.clone(),
    }
}

/// The title, what it means, what `git` said and what to do.
type Copy = (String, Option<String>, Option<String>, Option<String>);

fn copy(said: &Said) -> Copy {
    match said {
        Said::Updated(base) => (trf("Updated to latest {}", &[base]), None, None, None),
        Said::NotMoved(base) => (
            trf("Fetched {}", &[base]),
            Some(tr("This workspace wasn't changed.").to_owned()),
            None,
            Some(trf(
                "To update it, rebase from {} in Source Control.",
                &[base],
            )),
        ),
        Said::Told(notice) | Said::Retrying(notice) => failed(notice),
        Said::Suggest(behind) => suggested(behind),
        Said::SyncOn(branch) => (
            tr("Auto-sync is on").to_owned(),
            Some(trf(
                "orcxide updates {} when you create a workspace.",
                &[branch],
            )),
            None,
            None,
        ),
        Said::Synced { ahead, backup } => {
            let moved = if ahead.commits == 1 {
                trf("New branch {} has your 1 commit", &[backup])
            } else {
                trf(
                    "New branch {} has your {} commits",
                    &[backup, &ahead.commits.to_string()],
                )
            };
            let remote = format!("origin/{}", ahead.branch);
            (
                trf("{} synced", &[&ahead.branch]),
                Some(moved),
                None,
                Some(trf("{} now matches {}.", &[&ahead.branch, &remote])),
            )
        }
        Said::Restored { branch, backup } => (
            trf("{} restored", &[branch]),
            Some(trf("Your commits stay on {}", &[backup])),
            None,
            None,
        ),
        Said::Refused { title, reason } => (title.clone(), Some(reason.clone()), None, None),
    }
}

fn suggested(behind: &Behind) -> Copy {
    let said = if behind.commits == 1 {
        trf(
            "Local {} is 1 commit behind. orcxide can sync it so AI diffs stay accurate.",
            &[&behind.branch],
        )
    } else {
        trf(
            "Local {} is {} commits behind. orcxide can sync it so AI diffs stay accurate.",
            &[&behind.branch, &behind.commits.to_string()],
        )
    };
    let title = trf("Keep {} up to date?", &[&behind.branch]);
    (title, Some(said), None, None)
}

fn failed(notice: &BaseNotice) -> Copy {
    if let BaseNotice::LocalOnly(ahead) = notice {
        let said = if ahead.commits == 1 {
            trf("1 commit only on local {}.", &[&ahead.branch])
        } else {
            trf(
                "{} commits only on local {}.",
                &[&ahead.commits.to_string(), &ahead.branch],
            )
        };
        return (
            trf("{} not updated", &[&ahead.branch]),
            Some(said),
            None,
            None,
        );
    }
    if let BaseNotice::Shallow { branch } = notice {
        return (
            trf("Couldn't update local {}", &[branch]),
            Some(trf(
                "Only part of this repo's history was downloaded. Download the rest so orcxide can keep {} up to date.",
                &[branch],
            )),
            Some(UNSHALLOW.to_owned()),
            Some(trf(
                "Your new workspace isn't affected. The download runs in a terminal and can take a while for large repos. orcxide will try updating {} again the next time you create a workspace.",
                &[branch],
            )),
        );
    }
    let BaseNotice::Stale {
        base,
        remote,
        cause,
        reason,
    } = notice
    else {
        return (String::new(), None, None, None);
    };
    let impact = Some(tr("This workspace may be out of date.").to_owned());
    let title = trf("Couldn't fetch {}", &[base]);
    let both = || Some(tr("Check your network and Git credentials.").to_owned());
    match cause {
        Cause::Network => {
            let next = tr("Check your network connection.").to_owned();
            (title, impact, None, Some(next))
        }
        Cause::Auth => {
            let next = trf("Check your Git credentials for {}.", &[remote]);
            (title, impact, None, Some(next))
        }
        Cause::MissingBranch => (
            trf("{} no longer exists", &[base]),
            impact,
            None,
            Some(tr("Choose another base branch next time.").to_owned()),
        ),
        Cause::Other => match reason {
            Some(reason) => (title, impact, Some(reason.clone()), None),
            None => (title, impact, None, both()),
        },
    }
}

impl Workbench {
    /// Say what there is to say of the base of the workspace that was just made.
    pub(super) fn tell_of_base(&mut self, worktree: Option<PathBuf>, notice: BaseNotice) {
        self.sidebar.base_card = Some(BaseCard {
            worktree,
            said: Said::Told(notice),
        });
    }

    /// Say what is to be said of the base of the workspace that a change made: what came with it, or that the
    /// local base is behind.
    pub(super) fn say_of_new_base(
        &mut self,
        made: Option<PathBuf>,
        notice: Option<BaseNotice>,
        creating: bool,
        cx: &Context<Self>,
    ) {
        let Some(made) = made else {
            return;
        };
        if let Some(notice) = notice {
            self.tell_of_base(Some(made), notice);
        } else if creating {
            self.suggest_base_sync(made, cx);
        }
    }

    fn suggest_base_sync(&self, worktree: PathBuf, cx: &Context<Self>) {
        let kept = self.prefs.workspaces.as_ref();
        if kept.is_none_or(|w| w.update_local_base)
            || self.sidebar.base_suggestion_deferred.is_some()
            || self.guide.setup.kept.base_suggestion == BaseSuggestion::Closed
        {
            return;
        }
        let at = worktree.clone();
        let looking = cx.background_spawn(async move { behind_local_base(&at) });
        cx.spawn(async move |this, cx| {
            let Some(behind) = looking.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.suggest_for(worktree, behind, cx));
        })
        .detach();
    }

    /// Ask whether the local base is to be kept up to date; not the first time it is found behind.
    pub(super) fn suggest_for(
        &mut self,
        worktree: PathBuf,
        behind: Behind,
        cx: &mut Context<Self>,
    ) {
        if self.guide.setup.kept.base_suggestion == BaseSuggestion::NeverBehind {
            self.remember_guidance(|kept| kept.base_suggestion = BaseSuggestion::HeldBack);
            return;
        }
        if self.sidebar.base_card.is_none() {
            self.sidebar.base_card = Some(BaseCard {
                worktree: Some(worktree),
                said: Said::Suggest(behind),
            });
            cx.notify();
        }
    }

    /// "Not now" is quiet until orcxide starts again.
    fn defer_base_suggestion(&mut self, cx: &mut Context<Self>) {
        self.sidebar.base_suggestion_deferred = Some(std::time::Instant::now());
        self.sidebar.base_card = None;
        cx.notify();
    }

    fn keep_base_up_to_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.sidebar.base_card else {
            return;
        };
        let Said::Suggest(behind) = &card.said else {
            return;
        };
        card.said = Said::SyncOn(behind.branch.clone());
        let on = Some(true.into());
        self.write_setting("workspaces.update_local_base", on, window, cx);
        cx.notify();
    }

    /// The buttons of the question, or the way to the setting once it is answered.
    fn suggestion_buttons(said: &Said, cx: &Context<Self>) -> Option<Div> {
        let row = div().flex().justify_end().gap_2();
        match said {
            Said::Suggest(_) => Some(
                row.child(
                    div().debug_selector(|| "base-not-now".to_owned()).child(
                        Button::new("base-not-now")
                            .ghost()
                            .small()
                            .label(tr("Not now"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.defer_base_suggestion(cx);
                            })),
                    ),
                )
                .child(
                    div().debug_selector(|| "base-keep".to_owned()).child(
                        Button::new("base-keep")
                            .primary()
                            .small()
                            .label(tr("Keep up to date"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.keep_base_up_to_date(window, cx);
                            })),
                    ),
                ),
            ),
            Said::SyncOn(_) => Some(
                row.child(
                    Button::new("base-settings")
                        .ghost()
                        .small()
                        .label(tr("Settings"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.sidebar.base_card = None;
                            let section = super::settings::Section::SourceControl;
                            this.open_settings_at(section, window, cx);
                        })),
                ),
            ),
            _ => None,
        }
    }

    fn retry_the_base(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.sidebar.base_card else {
            return;
        };
        let Said::Told(notice @ BaseNotice::Stale { base, .. }) = &card.said else {
            return;
        };
        let (Some(worktree), base, notice) = (card.worktree.clone(), base.clone(), notice.clone())
        else {
            return;
        };
        card.said = Said::Retrying(notice.clone());
        cx.notify();
        let at = worktree.clone();
        let of = base.clone();
        let retrying = cx.background_spawn(async move { retry_base(&at, &of) });
        cx.spawn_in(window, async move |this, cx| {
            let retried = retrying.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let said = match retried {
                    Ok(Retried::Updated) => Said::Updated(base),
                    Ok(Retried::NotMoved) => Said::NotMoved(base),
                    Ok(Retried::Failed(notice)) => Said::Told(notice),
                    Err(error) => {
                        this.sidebar.report(error.to_string());
                        Said::Told(notice)
                    }
                };
                // A card that was closed meanwhile still gets its answer, but not over that of another workspace.
                let shown = this.sidebar.base_card.as_ref();
                if shown.is_none_or(|card| card.worktree.as_ref() == Some(&worktree)) {
                    this.sidebar.base_card = Some(BaseCard {
                        worktree: Some(worktree),
                        said,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Get the rest of the history in a terminal of the new workspace.
    fn download_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(worktree) = self.sidebar.base_card.take().and_then(|card| card.worktree) else {
            return;
        };
        self.show_workspace(Some(worktree.clone()), window, cx);
        // The shell stays, so that what was said can be read.
        let script = format!("{UNSHALLOW}; exec \"${{SHELL:-sh}}\" -l");
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), vec!["-c".to_owned(), script])),
            working_directory: Some(worktree),
        };
        self.open_tab(options, None, window, cx);
        self.remember();
        cx.notify();
    }

    fn stop_updating_the_base(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.base_card = None;
        self.write_setting(
            "workspaces.update_local_base",
            Some(false.into()),
            window,
            cx,
        );
        cx.notify();
    }

    /// Save the commits of the local base on a new branch and move it to `origin`'s.
    fn sync_the_base(&self, cx: &Context<Self>) {
        let Some(card) = &self.sidebar.base_card else {
            return;
        };
        let (Some(worktree), Said::Told(BaseNotice::LocalOnly(ahead))) =
            (card.worktree.clone(), &card.said)
        else {
            return;
        };
        let (ahead, at) = (ahead.clone(), worktree.clone());
        let syncing = cx.background_spawn(async move {
            let synced = sync_local_base(&at, &ahead);
            (ahead, synced)
        });
        cx.spawn(async move |this, cx| {
            let (ahead, synced) = syncing.await;
            let said = match synced {
                Ok(backup) => Said::Synced { ahead, backup },
                Err(why) => Said::Refused {
                    title: trf("{} not synced", &[&ahead.branch]),
                    reason: refused(&why, &ahead.branch),
                },
            };
            let _ = this.update(cx, |this, cx| this.say_of_base(worktree, said, cx));
        })
        .detach();
    }

    fn undo_the_sync(&self, cx: &Context<Self>) {
        let Some(card) = &self.sidebar.base_card else {
            return;
        };
        let (Some(worktree), Said::Synced { ahead, backup }) = (card.worktree.clone(), &card.said)
        else {
            return;
        };
        let (ahead, backup, at) = (ahead.clone(), backup.clone(), worktree.clone());
        let undoing = cx.background_spawn(async move {
            let undone = undo_local_base_sync(&at, &ahead);
            (ahead.branch, undone)
        });
        cx.spawn(async move |this, cx| {
            let (branch, undone) = undoing.await;
            let said = match undone {
                Ok(()) => Said::Restored { branch, backup },
                Err(why) => Said::Refused {
                    title: trf("{} not restored", &[&branch]),
                    reason: refused(&why, &branch),
                },
            };
            let _ = this.update(cx, |this, cx| this.say_of_base(worktree, said, cx));
        })
        .detach();
    }

    /// Show `said` of the workspace, unless another has the card by now.
    fn say_of_base(&mut self, worktree: PathBuf, said: Said, cx: &mut Context<Self>) {
        let shown = self.sidebar.base_card.as_ref();
        if shown.is_none_or(|card| card.worktree.as_ref() == Some(&worktree)) {
            self.sidebar.base_card = Some(BaseCard {
                worktree: Some(worktree),
                said,
            });
            cx.notify();
        }
    }

    fn close_base_card(&mut self, cx: &mut Context<Self>) {
        // Closing the question, and not putting it off, is not to be asked again.
        let asked = matches!(
            self.sidebar.base_card,
            Some(BaseCard {
                said: Said::Suggest(_),
                ..
            })
        );
        if asked {
            self.remember_guidance(|kept| kept.base_suggestion = BaseSuggestion::Closed);
        }
        self.sidebar.base_card = None;
        cx.notify();
    }

    /// What the card of a shallow clone offers: the history, and to leave the local base alone.
    fn history_buttons(
        in_a_workspace: bool,
        said: &Said,
        cx: &Context<Self>,
    ) -> (Option<Div>, Option<Div>) {
        let branch = match said {
            Said::Told(BaseNotice::Shallow { branch }) => branch,
            Said::Told(BaseNotice::LocalOnly(ahead)) => &ahead.branch,
            _ => return (None, None),
        };
        let shallow = matches!(said, Said::Told(BaseNotice::Shallow { .. }));
        let download = (in_a_workspace && shallow).then(|| {
            div().debug_selector(|| "base-download".to_owned()).child(
                Button::new("base-download")
                    .small()
                    .label(tr("Download"))
                    .tooltip(trf("Runs {} in a terminal", &[UNSHALLOW]))
                    .on_click(cx.listener(|this, _, window, cx| this.download_history(window, cx))),
            )
        });
        let stop = div().flex().child(
            Button::new("base-stop")
                .ghost()
                .xsmall()
                .label(trf("Stop checking {}", &[branch]))
                .on_click(
                    cx.listener(|this, _, window, cx| this.stop_updating_the_base(window, cx)),
                ),
        );
        (download, Some(stop))
    }

    /// "Sync" for a local base with commits of its own, and "Undo" once it was. A host is not worked on from here.
    fn sync_button(card: &BaseCard, cx: &Context<Self>) -> Option<Div> {
        let (id, button) = match &card.said {
            Said::Told(BaseNotice::LocalOnly(ahead)) if card.worktree.is_some() => {
                let remote = format!("origin/{}", ahead.branch);
                let tip = if ahead.commits == 1 {
                    trf("Move 1 commit to a new branch, then match {}", &[&remote])
                } else {
                    trf(
                        "Move {} commits to a new branch, then match {}",
                        &[&ahead.commits.to_string(), &remote],
                    )
                };
                let button = Button::new("base-sync")
                    .small()
                    .label(tr("Sync"))
                    .tooltip(tip)
                    .on_click(cx.listener(|this, _, _, cx| this.sync_the_base(cx)));
                ("base-sync", button)
            }
            Said::Synced { .. } => {
                let button = Button::new("base-undo")
                    .small()
                    .label(tr("Undo"))
                    .on_click(cx.listener(|this, _, _, cx| this.undo_the_sync(cx)));
                ("base-undo", button)
            }
            _ => return None,
        };
        Some(div().debug_selector(move || id.to_owned()).child(button))
    }

    /// The card of a base that could not be fetched, `above` the other cards at the bottom right.
    pub(super) fn stale_base_card(&self, above: usize, cx: &Context<Self>) -> Option<Div> {
        let card = self.sidebar.base_card.as_ref()?;
        if matches!(card.said, Said::Told(BaseNotice::Local { .. })) {
            return None;
        }
        let (title, impact, output, next) = copy(&card.said);
        let theme = cx.theme();
        let retrying = matches!(card.said, Said::Retrying(_));
        // Fetching a branch the remote no longer has cannot succeed, and a host is not fetched from here.
        let retryable = card.worktree.is_some()
            && match &card.said {
                Said::Told(BaseNotice::Stale { cause, .. })
                | Said::Retrying(BaseNotice::Stale { cause, .. }) => *cause != Cause::MissingBranch,
                _ => false,
            };
        let icon = if matches!(card.said, Said::Updated(_) | Said::SyncOn(_)) {
            IconName::Check
        } else {
            IconName::TriangleAlert
        };
        let close = Button::new("base-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| this.close_base_card(cx)));
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(Icon::new(icon).size_4().flex_none())
            .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
            .child(close);
        let retry = retryable.then(|| {
            let label = if retrying { "Fetching…" } else { "Try again" };
            div().debug_selector(|| "base-retry".to_owned()).child(
                Button::new("base-retry")
                    .small()
                    .label(tr(label))
                    .disabled(retrying)
                    .on_click(cx.listener(|this, _, window, cx| this.retry_the_base(window, cx))),
            )
        });
        let (download, stop) = Self::history_buttons(card.worktree.is_some(), &card.said, cx);
        let muted = theme.muted_foreground;
        let sync = Self::sync_button(card, cx);
        Some(
            div()
                .debug_selector(|| "stale-base".to_owned())
                .absolute()
                .right_4()
                .bottom(px([40., 200., 360., 520.][above.min(3)]))
                .w(px(340.))
                .occlude()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .child(heading)
                .children(impact.map(|impact| div().text_color(muted).child(impact)))
                .children(output.map(|output| {
                    div()
                        .p_2()
                        .rounded_md()
                        .bg(theme.muted)
                        .text_xs()
                        .text_color(muted)
                        .font_family(theme.mono_font_family.clone())
                        .child(output)
                }))
                .children(sync.map(|sync| div().flex().justify_end().child(sync)))
                .children(Self::suggestion_buttons(&card.said, cx))
                .when(next.is_some() || retry.is_some(), |card| {
                    card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().flex_1().children(next))
                            .children(retry)
                            .children(download),
                    )
                })
                .children(stop),
        )
    }

    /// "Workspace created from a local base".
    pub(super) fn local_base_dialog(
        &self,
        cx: &Context<Self>,
    ) -> Option<(&'static str, AnyElement)> {
        let Said::Told(BaseNotice::Local { requested, local }) =
            &self.sidebar.base_card.as_ref()?.said
        else {
            return None;
        };
        let said = trf(LOCAL_BASE, &[requested, local]);
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(said),
            )
            .child(
                div().flex().justify_end().child(
                    div().debug_selector(|| "base-got-it".to_owned()).child(
                        Button::new("base-got-it")
                            .primary()
                            .small()
                            .label(tr("Got it"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_base_card(cx))),
                    ),
                ),
            );
        Some((
            tr("Workspace created from a local base"),
            body.into_any_element(),
        ))
    }
}
