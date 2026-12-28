// What is said of the base of a new workspace follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/store/slices/worktrees/create/stale-base-fetch-copy.ts
//   src/renderer/src/store/slices/worktrees/create/stale-base-fetch-toast.tsx
//   src/renderer/src/components/sidebar/workspace-creation/base-ref-update/WorktreeBaseFallbackDialogSurface.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A new workspace that may be behind its base: the card when the base could not be fetched, with "Try again", and
//! the dialog when a local branch had to stand in for it.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{BaseNotice, Cause, Retried, retry_base};

use super::Workbench;
use crate::i18n::{tr, trf};

/// What the dialog of a local base says.
const LOCAL_BASE: &str = "The remote-tracking ref \"{}\" was unavailable, so orcxide used local \"{}\" instead. This workspace may not include the latest remote changes.";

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
    }
}

fn failed(notice: &BaseNotice) -> Copy {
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

    fn close_base_card(&mut self, cx: &mut Context<Self>) {
        self.sidebar.base_card = None;
        cx.notify();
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
        let icon = if matches!(card.said, Said::Updated(_)) {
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
        let muted = theme.muted_foreground;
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
                .when(next.is_some() || retry.is_some(), |card| {
                    card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().flex_1().children(next))
                            .children(retry),
                    )
                }),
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
