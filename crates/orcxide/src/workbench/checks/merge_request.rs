// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/HostedReviewActions.tsx
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/use-hosted-review-actions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The merge button of a merge request of GitLab in the panel, and what a draft or a closed one has in its place.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::github::branch::Pull;
use crate::github::hosted::item::{Change, Reference};
use crate::github::merge_request::Kind;
use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// The ways to merge, in Orca's order: the first is what the button does.
const METHODS: [&str; 3] = [
    "Squash and merge",
    "Create merge commit",
    "Rebase and merge",
];

fn change(method: &str, head: &str) -> Change {
    match method {
        "Squash and merge" => Change::Squash(head.to_owned()),
        "Create merge commit" => Change::Merge(head.to_owned()),
        _ => Change::Rebase,
    }
}

impl Workbench {
    pub(super) fn merge_request_actions(&self, pull: &Pull, cx: &Context<Self>) -> Option<Div> {
        let at = Reference {
            merge_request: true,
            number: pull.target.number,
        };
        match pull.state.as_str() {
            "OPEN" if pull.draft => Some(Self::draft_merge_request(at, cx)),
            "OPEN" => Some(Self::open_merge_request(pull, at, cx)),
            "CLOSED" => Some(div().flex().child(Self::merge_request_button(
                "checks-reopen",
                tr("Reopen MR"),
                at,
                Change::Reopen,
                cx,
            ))),
            "MERGED" => self.merged_actions(cx),
            _ => None,
        }
    }

    fn merge_request_button(
        id: &'static str,
        label: &'static str,
        at: Reference,
        change: Change,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        button(id, label, false, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                let directory = this.checks.directory.clone();
                this.ask_gitlab_at(at, change.clone(), &directory, None, window, cx);
            }))
    }

    fn draft_merge_request(at: Reference, cx: &Context<Self>) -> Div {
        let ready = Self::merge_request_button(
            "checks-ready",
            tr("Mark ready for review"),
            at,
            Change::Ready,
            cx,
        );
        let workbench = cx.weak_entity();
        let more = Button::new("checks-more")
            .debug_selector(|| "checks-more".to_owned())
            .icon(IconName::ChevronDown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                menu.item(Self::merge_request_item(
                    &workbench,
                    "Close MR",
                    at,
                    Change::Close,
                ))
            });
        div()
            .flex()
            .items_center()
            .gap_px()
            .child(ready)
            .child(more)
    }

    fn merge_request_item(
        workbench: &WeakEntity<Self>,
        label: &'static str,
        at: Reference,
        change: Change,
    ) -> PopupMenuItem {
        let workbench = workbench.clone();
        PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
            let _ = workbench.update(cx, |this, cx| {
                let directory = this.checks.directory.clone();
                this.ask_gitlab_at(at, change.clone(), &directory, None, window, cx);
            });
        })
    }

    fn open_merge_request(pull: &Pull, at: Reference, cx: &Context<Self>) -> Div {
        let kind = pull.merge_request.unwrap_or(Kind::Unreported);
        let ready = kind.direct_merge();
        let head = pull.head_commit.clone();
        let label = if ready {
            tr(METHODS[0])
        } else {
            tr(kind.label())
        };
        let primary = Button::new("checks-merge")
            .debug_selector(|| "checks-merge".to_owned())
            .label(label)
            .primary()
            .xsmall()
            .disabled(!ready)
            .on_click(cx.listener({
                let merge = change(METHODS[0], &head);
                move |this, _, window, cx| {
                    let directory = this.checks.directory.clone();
                    this.ask_gitlab_at(at, merge.clone(), &directory, None, window, cx);
                }
            }));
        let why = tr(kind.tooltip());
        let primary = div()
            .id("checks-merge-why")
            .child(primary)
            .when(!ready, |wrapped| {
                wrapped.tooltip(move |window, cx| Tooltip::new(why).build(window, cx))
            });
        let workbench = cx.weak_entity();
        let more = Button::new("checks-more")
            .debug_selector(|| "checks-more".to_owned())
            .icon(IconName::ChevronDown)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let act = |label, change| Self::merge_request_item(&workbench, label, at, change);
                METHODS
                    .iter()
                    .fold(menu, |menu, &method| {
                        menu.item(act(method, change(method, &head)).disabled(!ready))
                    })
                    .separator()
                    .item(act("Close MR", Change::Close))
            });
        div()
            .flex()
            .items_center()
            .gap_px()
            .child(primary)
            .child(more)
    }
}
