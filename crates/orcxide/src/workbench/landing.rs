//! The landing page: what stands where no workspace is chosen, after the last tab was closed.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/onboarding/landing/Landing.tsx` and `landing-layout.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::assets::IconName;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::dialog::button;
use super::switching::{NextWorkspace, PreviousWorkspace};
use super::{NewWorktree, Workbench};
use crate::i18n::tr;

impl Workbench {
    /// Whether the workspace in front has nothing open, which is when the window is on its landing page.
    pub(super) fn nothing_here(&self) -> bool {
        let workspace = self.workspace();
        let mut items = workspace.groups.iter().flat_map(|group| &group.items);
        self.cleanup.is_none()
            && workspace.tabs.is_empty()
            && !items.any(|item| item.is_view())
            && self.files_here().next().is_none()
    }

    pub(super) fn landing(&self, cx: &Context<Self>) -> AnyElement {
        let projects = &self.sidebar.projects;
        let worktrees = !projects.is_empty() && projects.iter().all(|p| !p.repository.folder);
        let create = if worktrees {
            "Create worktree"
        } else {
            "Create workspace"
        };
        let muted = cx.theme().muted_foreground;
        let act = |id: &'static str, icon: IconName, label: &'static str| {
            button(id, "", false, cx)
                .debug_selector(move || id.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).size_3p5())
                .child(tr(label))
        };
        let actions = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_2p5()
            .child(
                act("landing-add-project", IconName::FolderPlus, "Add project")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_repository(window, cx))),
            )
            .child(
                act("landing-create", IconName::GitBranchPlus, create).on_click(cx.listener(
                    |this, _, window, cx| {
                        // Without a project there is nothing to make it in: one is added first.
                        if this.sidebar.projects.is_empty() {
                            this.ask_repository(window, cx);
                        } else {
                            this.new_worktree(window, cx);
                        }
                    },
                )),
            );
        div()
            .id("landing")
            .debug_selector(|| "landing".to_owned())
            .track_focus(&self.overlay_focus)
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_center()
            .px_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_4()
                    .max_w(px(512.))
                    .py_8()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("orcxide"),
                    )
                    .children(
                        self.preflight_issues(cx)
                            .map(|card| card.w_full().max_w(px(384.))),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(tr(if projects.is_empty() {
                                "Add a project to get started."
                            } else {
                                "Select a workspace from the sidebar to begin."
                            })),
                    )
                    .child(actions)
                    .child(self.landing_shortcuts(create, cx)),
            )
            .into_any_element()
    }

    /// The keys that the page names.
    fn landing_shortcuts(&self, create: &'static str, cx: &Context<Self>) -> Div {
        let keys = |label: &'static str, action: &dyn Action| {
            let caps = cx
                .key_bindings()
                .borrow()
                .bindings_for_action(action)
                .next()
                .and_then(|binding| binding.keystrokes().first().cloned())
                .map(|stroke| Kbd::new(stroke.inner().clone()));
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_6()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr(label)),
                )
                .children(caps)
        };
        div()
            .mt_4()
            .flex()
            .flex_col()
            .gap_2()
            .min_w(px(280.))
            .text_sm()
            .when(!self.sidebar.projects.is_empty(), |list| {
                list.child(keys(create, &NewWorktree))
            })
            .child(keys("Move up workspace", &PreviousWorkspace))
            .child(keys("Move down workspace", &NextWorkspace))
    }
}
