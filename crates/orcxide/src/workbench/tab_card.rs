//! The card of a tab under the pointer: its whole title, what runs in it and, of a file, where it is.
//!
//! Ported from Orca: `src/renderer/src/components/tab-bar/strip/TabHoverCard.tsx`, the parts of the tabs of
//! `terminal-tabs/SortableTab.tsx`, `editor-tabs/EditorFileTab.tsx` and `browser-tabs/`, at commit ac959917b.
//! Copyright (c) 2026 Lovecast Inc. See `licenses/orca-MIT.txt`.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use super::presence::name_of;
use super::{Tab, Workbench};
use crate::i18n::tr;

/// What a card says.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Card {
    pub(super) title: SharedString,
    pub(super) description: Option<SharedString>,
    pub(super) program: SharedString,
}

/// Show `card` while the pointer rests on `pill`.
pub(super) fn with_card(pill: Stateful<Div>, card: Card, icon: IconName) -> Stateful<Div> {
    pill.tooltip(move |window, cx| {
        let card = card.clone();
        Tooltip::element(move |_, cx| {
            let muted = cx.theme().muted_foreground;
            div()
                .debug_selector(|| "tab-card".to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .max_w_80()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(card.title.clone()),
                        )
                        .children(
                            card.description
                                .clone()
                                .map(|said| div().text_color(muted).child(said)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(muted)
                        .child(Icon::new(icon).size_4().flex_none())
                        .child(card.program.clone()),
                )
        })
        .build(window, cx)
    })
}

/// The address of a page as a card says it, without the token that opens a Kagi session.
pub(super) fn url_label(url: &str) -> Option<String> {
    if url.is_empty() || url == "about:blank" {
        return None;
    }
    let url: String = url.chars().filter(|c| !c.is_control()).collect();
    let rest = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_name = host.rsplit('@').next().unwrap_or(host);
    let mut label = rest.to_owned();
    if matches!(host_name, "kagi.com" | "www.kagi.com")
        && let Some((before, query)) = label.split_once('?')
    {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|pair| !pair.starts_with("token="))
            .collect();
        label = if kept.is_empty() {
            before.to_owned()
        } else {
            format!("{before}?{}", kept.join("&"))
        };
    }
    if label == format!("{host}/") {
        label.pop();
    }
    Some(label)
}

impl Workbench {
    /// What runs in a tab: its agent, or else the shell.
    pub(super) fn tab_program(&self, tab: &Tab) -> SharedString {
        let agent = tab
            .agent
            .as_deref()
            .map(name_of)
            .filter(|name| !name.is_empty())
            .or_else(|| self.recognised_name(tab));
        if let Some(agent) = agent {
            return agent.into();
        }
        // The shell of a host is not known.
        let shell = std::env::var_os("SHELL").filter(|_| tab.host.is_none());
        shell
            .as_deref()
            .and_then(|shell| Path::new(shell).file_name())
            .map_or_else(
                || tr("Terminal").into(),
                |name| name.to_string_lossy().into_owned().into(),
            )
    }
}

#[cfg(test)]
mod tests;
