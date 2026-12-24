//! Find in page: a bar over the page, as in Orca.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/assemble-chrome/find/BrowserFind.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Ask;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

#[derive(Default)]
pub(super) struct Find {
    pub(super) open: bool,
    /// The marked occurrence and how many there are, once the page has said it.
    pub(super) found: Option<(u64, u64)>,
}

/// The field of the bar, and what listens to it.
pub(super) fn field(
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> (Entity<InputState>, Subscription) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in page...")));
    let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
        InputEvent::Change => this.find(0, window, cx),
        InputEvent::PressEnter { shift, .. } => {
            this.find(if *shift { -1 } else { 1 }, window, cx);
        }
        _ => {}
    });
    (input, events)
}

impl Workbench {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser.fields else {
            return;
        };
        let input = fields.find.clone();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.browser.find.open = true;
        // What was sought before is marked again.
        self.find(0, window, cx);
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.browser.find.open {
            return;
        }
        self.browser.find = Find::default();
        self.focus_page(window, cx);
        self.browse(Ask::Find(String::new(), 0), window, cx);
    }

    /// Look for what the field holds, going `by` occurrences on from the marked one.
    fn find(&mut self, by: i32, window: &Window, cx: &mut Context<Self>) {
        let Some(fields) = &self.browser.fields else {
            return;
        };
        if !self.browser.find.open || self.browser.picture.is_none() {
            return;
        }
        let sought = fields.find.read(cx).value().to_string();
        if sought.is_empty() {
            self.browser.find.found = None;
        }
        self.browse(Ask::Find(sought, by), window, cx);
    }

    pub(super) fn find_bar(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let fields = self.browser.fields.as_ref()?;
        if !self.browser.find.open {
            return None;
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .cursor_pointer()
                .child(label)
        };
        let count = self.browser.find.found.map(|(active, total)| {
            if total == 0 {
                tr("No matches").to_owned()
            } else {
                trf("{} of {}", &[&active.to_string(), &total.to_string()])
            }
        });
        let bar = div()
            .id("browser-find")
            .debug_selector(|| "browser-find".to_owned())
            .occlude()
            .absolute()
            .top_2()
            .right_2()
            .w(px(340.))
            .max_w_full()
            .flex()
            .items_center()
            .gap_1()
            .p_1()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_find(window, cx);
                }
            }))
            .child(div().flex_1().min_w_0().child(Input::new(&fields.find)))
            .when_some(count, |bar, count| {
                bar.child(
                    div()
                        .flex_none()
                        .text_color(cx.theme().muted_foreground)
                        .child(count),
                )
            })
            .child(
                button("browser-find-previous", "↑")
                    .on_click(cx.listener(|this, _, window, cx| this.find(-1, window, cx))),
            )
            .child(
                button("browser-find-next", "↓")
                    .on_click(cx.listener(|this, _, window, cx| this.find(1, window, cx))),
            )
            .child(
                button("browser-find-close", "×")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            );
        Some(bar)
    }
}
