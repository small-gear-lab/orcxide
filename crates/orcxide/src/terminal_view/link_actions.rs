// The card that a plain click on a link opens, its rows and its wording follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/link-actions/LinkActionPopover.tsx
//   src/renderer/src/components/terminal-pane/links/files/terminal-file-link-actions.ts
//   src/renderer/src/lib/browser/navigation/http-link-destinations.ts
// the card of a terminal handle and of a task ID, commit 7873f6ff7468:
//   src/renderer/src/components/terminal-pane/links/handles/terminal-handle-links.ts
// and what a plain and a middle click do, commit 544803b9c:
//   src/renderer/src/components/terminal-pane/links/gestures/terminal-link-click-behavior.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What can be done with a link that was clicked: open it where one says, or copy it.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::links::{Destination, Found};
use super::{PaneEvent, TerminalView, WebLinks};
use crate::browser::links::{opens_in_app, web};
use crate::config::{Config, LinkClick};
use crate::i18n::tr;

/// The card while it is open.
pub(super) struct LinkActions {
    /// Where the link was clicked, in the window.
    at: Point<Pixels>,
    destination: Destination,
    rows: Vec<Row>,
    copied: bool,
    /// What the page or the issue says of itself, when it could be asked for.
    preview: Option<AnyView>,
}

/// One thing that can be done with the link.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    label: &'static str,
    /// The click on the link that does the same.
    keys: Option<&'static str>,
    does: Does,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Does {
    Browse {
        url: String,
        in_app: bool,
    },
    Address(String),
    Open {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
    System(PathBuf),
    Terminal(String),
    Task(String),
}

const CLICK: &str = "Ctrl+Click";
const SHIFT_CLICK: &str = "\u{21e7}+Ctrl+Click";

/// The rows for a web link that the window opens: the browser that a Ctrl+click takes first.
fn browsers(url: &str, in_app: bool, inverts: bool) -> Vec<Row> {
    let primary = opens_in_app(url, false, in_app, inverts);
    let shifted = opens_in_app(url, true, in_app, inverts);
    let row = |in_app: bool, keys| Row {
        label: if in_app {
            "Orcxide Browser"
        } else {
            "System Browser"
        },
        keys,
        does: Does::Browse {
            url: url.to_owned(),
            in_app,
        },
    };
    let mut rows = vec![row(primary, Some(CLICK))];
    // A page to sign in for a program belongs to the system browser alone.
    if primary || opens_in_app(url, false, true, inverts) {
        rows.push(row(!primary, (shifted != primary).then_some(SHIFT_CLICK)));
    }
    rows
}

fn rows(destination: &Destination, web_links: WebLinks) -> Vec<Row> {
    match destination {
        Destination::Address(url) if web_links == WebLinks::Window && web(url) => {
            let browser = Config::load().unwrap_or_default().browser;
            browsers(
                url,
                browser.open_links_in_app,
                browser.open_links_modifier_inverts,
            )
        }
        Destination::Address(address) => vec![Row {
            label: "Open link",
            keys: Some(CLICK),
            does: Does::Address(address.clone()),
        }],
        Destination::File { path, line, column } => {
            let folder = path.is_dir();
            let open = Row {
                label: if folder { "Open folder" } else { "Open file" },
                keys: Some(CLICK),
                does: Does::Open {
                    path: path.clone(),
                    line: *line,
                    column: *column,
                },
            };
            let system = Row {
                label: "Open with default app",
                keys: Some(SHIFT_CLICK),
                does: Does::System(path.clone()),
            };
            vec![open, system]
        }
        Destination::Terminal(handle) => vec![Row {
            label: "Switch terminal",
            keys: Some(CLICK),
            does: Does::Terminal(handle.clone()),
        }],
        Destination::Task(id) => vec![Row {
            label: "Open task terminal",
            keys: Some(CLICK),
            does: Does::Task(id.clone()),
        }],
    }
}

impl TerminalView {
    /// After a plain click that selected nothing: the card of the link it was on.
    pub(super) fn offer_link_actions(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((found, pressed)) = self.pressed_link.take() else {
            return;
        };
        let selected = self
            .session
            .as_ref()
            .is_some_and(|session| session.selected_text().is_some());
        let same = self.link_at(at).is_some_and(|there: Found| there == found);
        if selected || !same {
            return;
        }
        match self.settings.link_click {
            LinkClick::Actions => self.show_link_actions(found, pressed, cx),
            LinkClick::Open => {
                self.open_link(at, false, cx);
            }
            LinkClick::Usual => {}
        }
    }

    /// A press of the middle button: whether it was on a web address and did something with it.
    pub(super) fn middle_click_link(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(found) = self
            .link_at(at)
            .filter(|found| matches!(found.destination, Destination::Address(_)))
        else {
            return false;
        };
        match self.settings.link_middle_click {
            LinkClick::Actions => self.show_link_actions(found, at, cx),
            LinkClick::Open => {
                self.open_link(at, false, cx);
            }
            LinkClick::Usual => return false,
        }
        true
    }

    fn show_link_actions(&mut self, found: Found, pressed: Point<Pixels>, cx: &mut Context<Self>) {
        self.actions = Some(LinkActions {
            at: pressed,
            rows: rows(&found.destination, self.web_links),
            destination: found.destination,
            copied: false,
            preview: None,
        });
        if let Some(Destination::Address(address)) = self.actions.as_ref().map(|c| &c.destination) {
            cx.emit(PaneEvent::LinkShown(address.clone()));
        }
        cx.notify();
    }

    /// Say under the actions of the link where it leads, while the card of `address` is still the one that is open.
    pub fn set_link_preview(&mut self, address: &str, preview: AnyView, cx: &mut Context<Self>) {
        let card = self.actions.as_mut().filter(
            |card| matches!(&card.destination, Destination::Address(shown) if shown == address),
        );
        if let Some(card) = card {
            card.preview = Some(preview);
            cx.notify();
        }
    }

    fn run_link_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(row) = self
            .actions
            .take()
            .and_then(|card| card.rows.get(at).cloned())
        else {
            return;
        };
        match row.does {
            Does::Browse { url, in_app } => cx.emit(PaneEvent::OpenLinkIn { url, in_app }),
            Does::Address(address) => cx.open_url(&address),
            Does::Open { path, line, column } => {
                cx.emit(PaneEvent::OpenFile { path, line, column });
            }
            Does::System(path) => cx.open_with_system(&path),
            Does::Terminal(handle) => cx.emit(PaneEvent::OpenTerminal(handle)),
            Does::Task(id) => cx.emit(PaneEvent::OpenTask(id)),
        }
        cx.notify();
    }

    fn copy_link(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.actions else {
            return;
        };
        let text = match &card.destination {
            Destination::Address(address) => address.clone(),
            Destination::File { path, .. } => path.to_string_lossy().into_owned(),
            Destination::Terminal(id) | Destination::Task(id) => id.clone(),
        };
        card.copied = true;
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.notify();
    }

    pub(super) fn link_card(&self, cx: &Context<Self>) -> Option<Deferred> {
        let card = self.actions.as_ref()?;
        // As in Orca, a terminal and a task have nothing to copy.
        let (destination, copy) = match &card.destination {
            Destination::Address(address) => (address.clone(), Some("Copy link")),
            Destination::File { path, .. } => {
                (path.to_string_lossy().into_owned(), Some("Copy file path"))
            }
            Destination::Terminal(id) | Destination::Task(id) => (id.clone(), None),
        };
        let copy_button = copy.map(|copy| {
            Button::new("link-copy")
                .debug_selector(|| "link-copy".to_owned())
                .ghost()
                .xsmall()
                .icon(if card.copied {
                    IconName::Check
                } else {
                    IconName::Copy
                })
                .tooltip(tr(if card.copied { "Copied" } else { copy }))
                .on_click(cx.listener(|this, _, _, cx| this.copy_link(cx)))
        });
        let settings = Button::new("link-settings")
            .debug_selector(|| "link-settings".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Settings)
            .tooltip(tr("Terminal link settings"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.actions = None;
                cx.emit(PaneEvent::LinkSettings);
                cx.notify();
            }));
        let head = div()
            .flex()
            .items_center()
            .gap_1()
            .px_1p5()
            .pb_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().line_clamp(2).child(destination))
            .children(copy_button)
            .child(settings);
        let rows = card.rows.iter().enumerate().map(|(at, row)| {
            div()
                .id(("link-row", at))
                .debug_selector(move || format!("link-row-{at}"))
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .px_1p5()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(cx.theme().accent))
                .child(tr(row.label))
                .children(row.keys.map(|keys| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(keys)
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.run_link_row(at, cx)))
        });
        let rows: Vec<_> = rows.collect();
        let shown = div()
            .debug_selector(|| "link-card".to_owned())
            .occlude()
            .min_w(px(208.0))
            .max_w(px(336.0))
            .p_1()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.actions = None;
                cx.notify();
            }))
            .child(head)
            .children(rows)
            .children(card.preview.clone());
        Some(deferred(
            anchored()
                .position(point(card.at.x, card.at.y - px(8.0)))
                .anchor(Anchor::BottomLeft)
                .snap_to_window_with_margin(px(8.0))
                .child(shown),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Does, browsers};

    fn offered(url: &str, in_app: bool, inverts: bool) -> Vec<(bool, bool)> {
        browsers(url, in_app, inverts)
            .into_iter()
            .map(|row| match row.does {
                Does::Browse { in_app, .. } => (in_app, row.keys.is_some()),
                _ => unreachable!("only browsers"),
            })
            .collect()
    }

    #[test]
    fn the_browsers_of_a_link_are_offered_the_one_of_a_click_first() {
        let url = "http://h/";
        assert_eq!(offered(url, true, false), [(true, true), (false, true)]);
        // Shift leads to the system browser, not to the other one, unless the setting says so.
        assert_eq!(offered(url, false, false), [(false, true), (true, false)]);
        assert_eq!(offered(url, false, true), [(false, true), (true, true)]);
        let sign_in = "https://h/a?client_id=a&redirect_uri=b&response_type=code";
        assert_eq!(offered(sign_in, true, false), [(false, true)]);
    }
}
