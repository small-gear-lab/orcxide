// The wording, the card, the question of several branches and the choice to always delete them follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/sidebar/workspace-actions/deletion/preserved-branch-toast.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/preserved-branch-batch-toast.tsx
//   src/renderer/src/components/sidebar/workspace-actions/deletion/PreservedBranchBatchReviewDialog.tsx
//   src/renderer/src/store/slices/worktrees/teardown/complete-preserved-branch-cleanup.ts
//   src/renderer/src/store/slices/worktrees/teardown/preserved-branch-force-delete-failure.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Saying that the branch of a removed worktree was kept, as it is not merged, and offering to delete it after all.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{
    BranchRefusal, Local, branch_protection, commits_only_in, force_delete_branch, kept_branch,
};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use crate::i18n::{tr, trf};

/// A branch that stayed when its worktree went.
#[derive(Debug, Clone)]
pub(super) struct Kept {
    pub(super) repository: PathBuf,
    pub(super) project: String,
    pub(super) branch: String,
    /// Where it was then: it is only deleted while it is still there.
    pub(super) head: String,
    /// The commits that are on no other branch.
    pub(super) lost: Vec<String>,
    /// Why it is not offered for deletion, or why deleting it will be refused.
    pub(super) protection: Option<BranchRefusal>,
}

#[derive(Default)]
pub(super) struct KeptBranches {
    pub(super) list: Vec<Kept>,
    /// New branches that hold the commits of removed worktrees that had no branch.
    pub(super) saved: Vec<String>,
    /// The question of several is open, with these chosen.
    pub(super) review: Option<BTreeSet<usize>>,
}

/// How many commits of a branch the question of several names.
const NAMED: usize = 3;

fn reason(refusal: &BranchRefusal) -> String {
    match refusal {
        BranchRefusal::CheckedOut => tr("Checked out in another worktree.").to_owned(),
        BranchRefusal::Moved => tr("Changed since the workspace was deleted.").to_owned(),
        BranchRefusal::Protected => tr("This branch is protected.").to_owned(),
        BranchRefusal::Unverified => {
            tr("Could not verify the default branch. Review it in Git.").to_owned()
        }
        BranchRefusal::Failed(said) => trf("Unexpected error. {}", &[said]),
    }
}

impl Workbench {
    /// Look whether `branch` outlived the removal of its worktree, and say so, or delete it when the user asked
    /// for that once and for all.
    pub(super) fn say_kept_branch(
        &self,
        repository: PathBuf,
        branch: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let project = self.repository_name(&repository);
        let always = self.deletes_kept_branches();
        let looked_at = (repository.clone(), branch.clone());
        let looking = cx.background_spawn(async move {
            let (repository, branch) = looked_at;
            let head = kept_branch(&repository, &branch)?;
            // One that cannot be deleted by itself is said as any other.
            if always && force_delete_branch(&repository, &branch, &head).is_ok() {
                return None;
            }
            let lost = commits_only_in(&repository, &branch).unwrap_or_default();
            let protection = branch_protection(&Local, &repository, &branch);
            Some((head, lost, protection))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some((head, lost, protection)) = looking.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let shown = &mut this.sidebar.kept.list;
                shown.retain(|k| (&k.repository, &k.branch) != (&repository, &branch));
                shown.push(Kept {
                    repository,
                    project,
                    branch,
                    head,
                    lost,
                    protection,
                });
                this.sidebar.kept.review = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn close_kept_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.kept.list.clear();
        self.sidebar.kept.review = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Ask before the one branch of the card is deleted: its commits go with it.
    pub(super) fn ask_force_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kept) = self.sidebar.kept.list.first().cloned() else {
            return;
        };
        let mut lines = vec![
            Line::Text(kept.branch.clone()),
            Line::Text(tr("Unmerged commits will be lost.").to_owned()),
        ];
        lines.extend(listed("Commits that will be lost: {}", &kept.lost));
        let title = tr("Delete unmerged branch").to_owned();
        let delete = Choice::new(
            "force-delete",
            "Force Delete Branch",
            true,
            move |this, window, cx| this.delete_kept(vec![kept.clone()], window, cx),
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Delete these branches, and say which could not be.
    pub(super) fn delete_kept(
        &mut self,
        chosen: Vec<Kept>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.kept.list.retain(|kept| {
            !chosen
                .iter()
                .any(|c| (&c.repository, &c.branch) == (&kept.repository, &kept.branch))
        });
        self.sidebar.kept.review = None;
        self.focus_active(window, cx);
        cx.notify();
        let deleting = cx.background_spawn(async move {
            let count = chosen.len();
            let failed: Vec<String> = chosen
                .into_iter()
                .filter_map(|kept| {
                    let refusal =
                        force_delete_branch(&kept.repository, &kept.branch, &kept.head).err()?;
                    let title = trf("Couldn’t delete “{}”", &[&kept.branch]);
                    Some(format!("{title}: {}", reason(&refusal)))
                })
                .collect();
            (count, failed)
        });
        cx.spawn(async move |this, cx| {
            let (count, mut failed) = deleting.await;
            if failed.is_empty() {
                return;
            }
            if count > 1 {
                let deleted = (count - failed.len()).to_string();
                failed.insert(
                    0,
                    trf(
                        "{} deleted, {} not deleted",
                        &[&deleted, &failed.len().to_string()],
                    ),
                );
            }
            let _ = this.update(cx, |this, cx| {
                this.sidebar.report(failed.join("\n"));
                cx.notify();
            });
        })
        .detach();
    }

    /// Keep that kept branches are deleted from now on, and delete the one of the card.
    fn always_delete_kept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_kept_branches_from_now();
        self.put_setting(
            "workspaces.delete_kept_branches",
            Some(true.into()),
            window,
            cx,
        );
        let chosen = self.sidebar.kept.list.clone();
        self.delete_kept(chosen, window, cx);
    }

    fn repository_name(&self, repository: &Path) -> String {
        self.sidebar
            .projects
            .iter()
            .find(|p| p.repository.path == repository)
            .map_or_else(
                || super::removal::file_name(repository),
                |p| p.repository.name.clone(),
            )
    }

    /// The card that names the new branches of the commits that no branch held.
    pub(super) fn saved_commits_card(&self, cx: &Context<Self>) -> Option<Div> {
        let saved = &self.sidebar.kept.saved;
        if saved.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let close = Button::new("saved-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.kept.saved.clear();
                cx.notify();
            }));
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::BOLD)
                    .child(tr("Worktree deleted, commits saved")),
            )
            .child(close);
        let branches = saved.iter().map(|branch| {
            div()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .font_family("monospace")
                .text_xs()
                .truncate()
                .child(branch.clone())
        });
        Some(
            div()
                .debug_selector(|| "saved-commits".to_owned())
                .absolute()
                .left_4()
                .bottom_4()
                .w(px(320.))
                .occlude()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .child(heading.w_full())
                .child(tr("Its unpushed commits are on this new branch."))
                .children(branches),
        )
    }

    /// The card at the bottom right.
    pub(super) fn kept_branch_card(&self, cx: &Context<Self>) -> Option<Div> {
        let list = &self.sidebar.kept.list;
        let first = list.first()?;
        let theme = cx.theme();
        let above = usize::from(self.update_card(cx).is_some())
            + usize::from(self.notice_card(cx).is_some());
        let bottom = [40., 200., 360.][above];
        let one = list.len() == 1;
        let title = if one {
            tr("Worktree deleted, branch kept").to_owned()
        } else {
            trf("{} workspaces removed", &[&list.len().to_string()])
        };
        let close = Button::new("kept-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, window, cx| this.close_kept_branches(window, cx)));
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
            .child(
                div()
                    .debug_selector(|| "kept-close".to_owned())
                    .child(close),
            );
        let body = if one {
            Self::one_kept_branch(first, cx)
        } else {
            Self::several_kept_branches(list.len(), cx)
        };
        Some(
            div()
                .debug_selector(|| "kept-branch".to_owned())
                .absolute()
                .right_4()
                .bottom(px(bottom))
                .w(px(320.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .child(heading)
                .child(body),
        )
    }

    /// What the card says of one branch.
    fn one_kept_branch(first: &Kept, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let branch = div()
            .px_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .font_family("monospace")
            .text_xs()
            .truncate()
            .child(first.branch.clone());
        // A default branch is kept: nothing is offered.
        if first.protection == Some(BranchRefusal::Protected) {
            return div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(tr("This branch is protected."))
                .child(branch);
        }
        let delete = Button::new("kept-force-delete")
            .danger()
            .small()
            .label(tr("Force Delete Branch"))
            .on_click(cx.listener(|this, _, window, cx| this.ask_force_delete(window, cx)));
        let this = cx.entity();
        let more = Button::new("kept-more")
            .danger()
            .small()
            .icon(IconName::ChevronDown)
            .tooltip(tr("More branch delete options"))
            .dropdown_menu(move |menu, _, _| {
                let this = this.clone();
                menu.item(
                    PopupMenuItem::new(tr("Always delete preserved branches")).on_click(
                        move |_, window, cx| {
                            this.update(cx, |this, cx| this.always_delete_kept(window, cx));
                        },
                    ),
                )
                .label(tr(
                    "Applies to branches kept after future workspace deletions.",
                ))
            });
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(if first.protection.is_some() {
                tr("orcxide couldn’t verify the default branch.")
            } else {
                tr("Git couldn't safely delete it.")
            })
            .child(branch)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(|| "kept-force-delete".to_owned())
                            .child(delete),
                    )
                    .child(more),
            )
    }

    /// What the card says of several.
    fn several_kept_branches(count: usize, cx: &Context<Self>) -> Div {
        let review = Button::new("kept-review")
            .outline()
            .small()
            .label(tr("Review"))
            .on_click(cx.listener(|this, _, _, cx| {
                let all = (0..this.sidebar.kept.list.len()).collect();
                this.sidebar.kept.review = Some(all);
                cx.notify();
            }));
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(trf("{} branches to review", &[&count.to_string()])),
            )
            .child(
                div()
                    .debug_selector(|| "kept-review".to_owned())
                    .child(review),
            )
    }

    /// The cards at the bottom right.
    pub(super) fn corner_cards(&self, cx: &Context<Self>) -> impl Iterator<Item = Div> {
        let under = usize::from(self.update_card(cx).is_some())
            + usize::from(self.notice_card(cx).is_some())
            + usize::from(self.kept_branch_card(cx).is_some());
        let below = usize::from(self.update_card(cx).is_some())
            + usize::from(self.notice_card(cx).is_some())
            + usize::from(self.kept_branch_card(cx).is_some());
        [
            self.update_card(cx),
            self.notice_card(cx),
            self.kept_branch_card(cx),
            self.saved_commits_card(cx),
            self.resorted_card(cx),
            self.project_filter_panel(cx),
            self.swept_card(cx),
            self.agent_update_card(under, cx),
            self.cleared_toast(cx),
            self.upgrade_toast(cx),
            self.stale_base_card(below, cx),
            self.work_intro_card(under, cx),
            self.hint_card(under, cx),
            self.hooks_card(under, cx),
        ]
        .into_iter()
        .flatten()
    }

    /// A branch of the question of several, with what it alone holds.
    fn kept_row(at: usize, kept: &Kept, chosen: bool, cx: &Context<Self>) -> Div {
        let check = Checkbox::new(("kept-branch", at))
            .label(kept.branch.clone())
            .checked(chosen)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                if let Some(chosen) = &mut this.sidebar.kept.review {
                    if *checked {
                        chosen.insert(at);
                    } else {
                        chosen.remove(&at);
                    }
                    cx.notify();
                }
            }));
        let short: String = kept.head.chars().take(7).collect();
        let commits = kept.lost.iter().take(NAMED).cloned();
        let more = (kept.lost.len() > NAMED)
            .then(|| trf("and {} more", &[&(kept.lost.len() - NAMED).to_string()]));
        div().flex().flex_col().child(check).child(
            div()
                .pl_6()
                .flex()
                .flex_col()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{} · {short}", kept.project))
                .children(commits.chain(more).map(|line| div().truncate().child(line))),
        )
    }

    /// The question of several branches, over the window.
    pub(super) fn kept_review_view(
        &self,
        cx: &Context<Self>,
    ) -> Option<(&'static str, AnyElement)> {
        let chosen = self.sidebar.kept.review.as_ref()?;
        let list = &self.sidebar.kept.list;
        if list.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let all = chosen.len() == list.len();
        let select_all = Checkbox::new("kept-all")
            .label(tr("Select all"))
            .checked(all)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                let count = this.sidebar.kept.list.len();
                let chosen = if *checked {
                    (0..count).collect()
                } else {
                    BTreeSet::new()
                };
                this.sidebar.kept.review = Some(chosen);
                cx.notify();
            }));
        let rows = list
            .iter()
            .enumerate()
            .map(|(at, kept)| Self::kept_row(at, kept, chosen.contains(&at), cx));
        let count = chosen.len().to_string();
        let selected = trf("{} selected", &[&count]);
        let delete_label = if chosen.is_empty() {
            tr("Delete").to_owned()
        } else {
            trf("Delete {}", &[&count])
        };
        let none = chosen.is_empty();
        let cancel = Button::new("kept-cancel")
            .ghost()
            .small()
            .label(tr("Cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.kept.review = None;
                cx.notify();
            }));
        let delete = Button::new("kept-delete")
            .danger()
            .small()
            .label(delete_label)
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(chosen) = this.sidebar.kept.review.clone().filter(|c| !c.is_empty())
                else {
                    return;
                };
                let chosen = chosen
                    .iter()
                    .filter_map(|&at| this.sidebar.kept.list.get(at).cloned())
                    .collect();
                this.delete_kept(chosen, window, cx);
            }));
        let content = div()
            .debug_selector(|| "kept-review-dialog".to_owned())
            .flex()
            .flex_col()
            .gap_3()
            .child(tr("Unmerged commits will be lost."))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(select_all)
                    .child(div().text_color(muted).child(selected)),
            )
            .child(div().flex().flex_col().gap_2().children(rows))
            .child(
                div().flex().justify_end().gap_2().child(cancel).child(
                    div()
                        .debug_selector(|| "kept-delete".to_owned())
                        .opacity(if none { 0.5 } else { 1. })
                        .child(delete),
                ),
            );
        let title = if list.len() == 1 {
            tr("Delete unmerged branch")
        } else {
            tr("Delete unmerged branches")
        };
        Some((title, content.into_any_element()))
    }
}
