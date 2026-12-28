// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/pull-request-page/actions/status-strip.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The strip under the tabs of a pull request: where it stands, and the one action that moves it forward.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Open;
use crate::github::item::{Detail, Target};
use crate::github::items::Act;
use crate::github::merge_state::{self, AutoMerge, Decision, Tone, method_label};
use crate::github::write::Write;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// What the strip says, and the tooltip that names what is in the way of merging.
fn said(detail: &Detail, decision: Decision) -> (String, Option<&'static str>, Tone) {
    let fixed = |label: &'static str, tone| (tr(label).to_owned(), None, tone);
    match detail.state.as_str() {
        "MERGED" if detail.base.is_empty() => fixed("Merged", Tone::Neutral),
        "MERGED" => (trf("Merged into {}", &[&detail.base]), None, Tone::Neutral),
        "CLOSED" => fixed("Closed", Tone::Danger),
        _ if detail.draft => fixed("Draft", Tone::Neutral),
        _ => {
            let tooltip = Some(tr(decision.tooltip()));
            let count = detail.broken.to_string();
            match detail.broken {
                0 => (
                    tr(decision.kind.label()).to_owned(),
                    tooltip,
                    decision.kind.tone(),
                ),
                1 => (trf("{} check failing", &[&count]), tooltip, Tone::Danger),
                _ => (trf("{} checks failing", &[&count]), tooltip, Tone::Danger),
            }
        }
    }
}

/// The button that merges, or sets auto-merge, and the menu with every way to do it.
fn merging(open: &Open, detail: &Detail, decision: Decision, cx: &Context<Workbench>) -> Div {
    let methods = if detail.merge_methods.is_empty() {
        merge_state::methods(&[], None)
    } else {
        detail.merge_methods.clone()
    };
    let first = methods.first().copied().unwrap_or("SQUASH");
    let auto = decision.auto_merge.map(|auto| {
        let how = if auto == AutoMerge::Disable {
            Act::DisableAutoMerge
        } else {
            Act::AutoMerge
        };
        (auto.label(), how)
    });
    let (label, how) = auto.map_or_else(
        || (tr(method_label(first)), Act::Merge(Some(first))),
        |(label, how)| (tr(label), how),
    );
    let direct = decision.direct_merge;
    let (target, directory) = (open.target.clone(), open.directory.clone());
    let primary = Button::new("item-merge")
        .debug_selector(|| "item-merge".to_owned())
        .label(label)
        .xsmall()
        // With broken checks a merge that stands out would read as safe.
        .map(|button| {
            if detail.broken == 0 {
                button.primary()
            } else {
                button.outline()
            }
        })
        .disabled(auto.is_none() && !direct)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.act_on_pull(&target, how, directory.clone(), window, cx);
        }));
    let (target, directory, url) = (
        open.target.clone(),
        open.directory.clone(),
        detail.url.clone(),
    );
    let workbench = cx.weak_entity();
    let more = Button::new("item-merge-options")
        .debug_selector(|| "item-merge-options".to_owned())
        .icon(IconName::ChevronDown)
        .xsmall()
        .dropdown_menu(move |menu, _, _| {
            let act = |label: &'static str, how: Act| {
                let (workbench, target) = (workbench.clone(), target.clone());
                let directory = directory.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.act_on_pull(&target, how, directory.clone(), window, cx);
                    });
                })
            };
            let menu = match auto {
                Some((label, how)) => menu.item(act(tr(label), how)).separator(),
                None => menu,
            };
            let url = url.clone();
            methods
                .iter()
                .fold(menu, |menu, &method| {
                    let item = act(tr(method_label(method)), Act::Merge(Some(method)));
                    menu.item(item.disabled(!direct))
                })
                .separator()
                .item(
                    PopupMenuItem::new(tr("Open GitHub merge box"))
                        .on_click(move |_, _, cx| open_page(&url, cx)),
                )
        });
    div().flex().gap_px().child(primary).child(more)
}

fn open_page(url: &str, cx: &App) {
    if url.starts_with("https://") {
        cx.open_url(url);
    }
}

/// A button of the strip that asks about `write`.
fn asking(
    id: &'static str,
    label: &'static str,
    write: Write,
    open: &Open,
    cx: &Context<Workbench>,
) -> AnyElement {
    let directory = open.directory.clone();
    button(id, label, false, cx)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.ask_write(write.clone(), directory.clone(), window, cx);
        }))
        .into_any_element()
}

fn action(
    open: &Open,
    detail: &Detail,
    decision: Decision,
    cx: &Context<Workbench>,
) -> Option<AnyElement> {
    let target: Target = open.target.clone();
    match detail.state.as_str() {
        "CLOSED" => {
            let reopen = Write::Reopen { target };
            Some(asking("item-reopen", tr("Reopen"), reopen, open, cx))
        }
        "OPEN" if detail.draft => {
            let ready = Write::Ready {
                target,
                draft: false,
            };
            Some(asking(
                "item-ready",
                tr("Ready for review"),
                ready,
                open,
                cx,
            ))
        }
        // Conflicts are solved outside of this page.
        "OPEN" if decision.kind == merge_state::Kind::Conflicts && detail.broken == 0 => {
            let url = detail.url.clone();
            Some(
                button("item-conflicts", tr("Open on GitHub"), false, cx)
                    .on_click(move |_, _, cx| open_page(&url, cx))
                    .into_any_element(),
            )
        }
        "OPEN" => Some(merging(open, detail, decision, cx).into_any_element()),
        _ => None,
    }
}

pub(super) fn strip(open: &Open, detail: &Detail, cx: &Context<Workbench>) -> Div {
    let decision = merge_state::resolve(
        &detail.state,
        detail.draft,
        &detail.standing,
        detail.outcome,
    );
    let (text, tooltip, tone) = said(detail, decision);
    let colour = match tone {
        Tone::Neutral => cx.theme().muted_foreground,
        Tone::Success => cx.theme().success,
        Tone::Warning => cx.theme().warning,
        Tone::Danger => cx.theme().danger,
    };
    let text = div()
        .id("item-standing")
        .min_w_0()
        .truncate()
        .child(text)
        .when_some(tooltip, |text, why| {
            text.tooltip(move |window, cx| Tooltip::new(why).build(window, cx))
        });
    div()
        .debug_selector(|| "item-strip".to_owned())
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().flex_none().size_2().rounded_full().bg(colour))
        .child(text)
        .child(div().flex_1())
        .children(action(open, detail, decision, cx))
}
