// The search panel, its states and its wording follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/terminal-pane/search/TerminalSearch.tsx
//   src/renderer/src/components/terminal-pane/search/terminal-search-options.ts
//   src/renderer/src/lib/text-search/find-query-bounds.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The search panel over the terminal: Enter goes to the next match, Shift+Enter to the one before, Escape closes it.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::{Found, MOST, Query, Rgb, Towards};

use super::TerminalView;
use crate::i18n::tr;

/// A longer query is not searched for.
const LONGEST: usize = 2 * 1024;
/// How long after the output changed the matches are counted again.
const RECOUNT: Duration = Duration::from_millis(200);
/// The backgrounds of the matches, and the edge of the current one.
pub(super) const MATCH: u32 = 0x005c_4a00;
pub(super) const CURRENT: u32 = 0x00c4_580e;
pub(super) const CURRENT_EDGE: u32 = 0x00ff_cf6b;
/// The characters on them, as those backgrounds are dark.
pub(super) const TEXT: Rgb = Rgb {
    r: 0xff,
    g: 0xff,
    b: 0xff,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Status {
    /// Nothing to look for.
    #[default]
    Empty,
    TooLong,
    BadPattern,
    Found(Found),
}

impl Status {
    /// What stands beside the field.
    pub(super) fn said(self) -> Option<SharedString> {
        match self {
            Self::Empty => None,
            Self::TooLong => Some(tr("Shorten search").into()),
            Self::BadPattern => Some(tr("Invalid regex").into()),
            Self::Found(found) => Some(match found {
                Found { count: 0, .. } => tr("No results").into(),
                Found {
                    current: Some(at),
                    count,
                } => format!("{}/{count}", at + 1).into(),
                Found { count, .. } if count >= MOST => format!("{count}+").into(),
                // None of them is selected, as after the output cleared the selection.
                Found { count, .. } => format!("0/{count}").into(),
            }),
        }
    }
}

pub(super) struct Find {
    input: Entity<InputState>,
    open: bool,
    /// How it matches; the text is that of the field.
    how: Query,
    pub(super) status: Status,
    /// A count is on its way.
    counting: bool,
    _events: Subscription,
}

impl TerminalView {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.find.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search...")));
            let events = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => this.query_changed(cx),
                InputEvent::PressEnter { shift, .. } => {
                    let towards = if *shift {
                        Towards::Older
                    } else {
                        Towards::Newer
                    };
                    this.find_next(towards, cx);
                }
                _ => {}
            });
            Find {
                input,
                open: false,
                how: Query::default(),
                status: Status::Empty,
                counting: false,
                _events: events,
            }
        });
        let again = !std::mem::replace(&mut find.open, true);
        find.input.update(cx, |input, cx| {
            input.focus(window, cx);
            // What was typed before is replaced by what is typed now.
            let all = input.value().len();
            input.set_selected_range(0..all, cx);
        });
        if again {
            self.query_changed(cx);
        }
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find {
            find.open = false;
        }
        if let Some(session) = &self.session {
            // Nothing to search for is not a mistake.
            let _ = session.highlight(None);
            session.clear_selection();
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Search for what the panel says now, from the match it is on.
    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(find)) = (&self.session, &mut self.find) else {
            return;
        };
        let query = Query {
            text: find.input.read(cx).value().to_string(),
            ..find.how.clone()
        };
        let wanted = (!query.text.is_empty() && query.text.len() <= LONGEST).then_some(&query);
        let taken = session.highlight(wanted);
        find.status = if query.text.len() > LONGEST {
            Status::TooLong
        } else if wanted.is_none() {
            Status::Empty
        } else if taken.is_err() {
            Status::BadPattern
        } else {
            session.search(Towards::Here);
            Status::Found(session.found())
        };
        if !matches!(find.status, Status::Found(_)) {
            session.clear_selection();
        }
        cx.notify();
    }

    fn find_next(&mut self, towards: Towards, cx: &mut Context<Self>) {
        let (Some(session), Some(find)) = (&self.session, &mut self.find) else {
            return;
        };
        if matches!(find.status, Status::Found(_)) {
            session.search(towards);
            find.status = Status::Found(session.found());
            cx.notify();
        }
    }

    /// Count again in a moment, when the output changed under an open panel.
    pub(super) fn recount(&mut self, cx: &Context<Self>) {
        let Some(find) = &mut self.find else { return };
        if !find.open || find.counting || !matches!(find.status, Status::Found(_)) {
            return;
        }
        find.counting = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RECOUNT).await;
            // Fails only when the pane is gone.
            let _ = this.update(cx, |this, cx| {
                let (Some(session), Some(find)) = (&this.session, &mut this.find) else {
                    return;
                };
                find.counting = false;
                if matches!(find.status, Status::Found(_)) {
                    find.status = Status::Found(session.found());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn find_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let find = self.find.as_ref().filter(|find| find.open)?;
        let button = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(label))
        };
        let failed = matches!(find.status, Status::TooLong | Status::BadPattern);
        let unavailable = !matches!(find.status, Status::Found(Found { count: 1.., .. }));
        Some(
            div()
                .absolute()
                .top_2()
                .right_2()
                .w(px(372.0))
                .max_w_full()
                // What is pressed here is not for the terminal below.
                .occlude()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_md()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_find(window, cx);
                    }
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&find.input).small().appearance(false)),
                )
                .child(
                    button("find-case", IconName::CaseSensitive, "Case sensitive")
                        .selected(find.how.case_sensitive)
                        .when(find.how.case_sensitive, Button::secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(find) = &mut this.find {
                                find.how.case_sensitive = !find.how.case_sensitive;
                            }
                            this.query_changed(cx);
                        })),
                )
                .child(
                    button("find-regex", IconName::Regex, "Regex")
                        .selected(find.how.regex)
                        .when(find.how.regex, Button::secondary)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(find) = &mut this.find {
                                find.how.regex = !find.how.regex;
                            }
                            this.query_changed(cx);
                        })),
                )
                .children(find.status.said().map(|said| {
                    div()
                        .flex_none()
                        .max_w_32()
                        .px_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .when(failed, |said| said.text_color(cx.theme().danger))
                        .child(said)
                }))
                .child(
                    button("find-previous", IconName::ChevronUp, "Previous match")
                        .disabled(unavailable)
                        .on_click(cx.listener(|this, _, _, cx| this.find_next(Towards::Older, cx))),
                )
                .child(
                    button("find-next", IconName::ChevronDown, "Next match")
                        .disabled(unavailable)
                        .on_click(cx.listener(|this, _, _, cx| this.find_next(Towards::Newer, cx))),
                )
                .child(div().flex_none().w_px().h_4().bg(cx.theme().border))
                .child(
                    button("find-close", IconName::X, "Close")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
                ),
        )
    }
}
