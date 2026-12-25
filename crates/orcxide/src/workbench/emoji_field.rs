// The emoji button and the suggestions of a name field follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/components/workspace-emoji/WorkspaceEmojiPickerButton.tsx
//   src/renderer/src/components/workspace-emoji/WorkspaceEmojiPickerPanel.tsx
//   src/renderer/src/components/workspace-emoji/WorkspaceEmojiSuggestionPopover.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The emoji of a name field: the picker under its button, and what `:` suggests while it is typed.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use crate::emoji;
use crate::i18n::tr;

/// How many emoji a search shows.
const FOUND: usize = 48;

/// An emoji and the shortcode it was found by.
type Found = Vec<(&'static str, &'static str)>;

/// What is open under a name field.
#[derive(Default)]
pub(super) struct EmojiField {
    /// The field whose picker is open, and the search of the picker.
    picker: Option<(Entity<InputState>, Entity<InputState>)>,
    /// The field that a shortcode is typed in, and what it suggests.
    suggested: Option<(Entity<InputState>, Found)>,
}

fn put(
    input: &Entity<InputState>,
    (value, cursor): (String, usize),
    window: &mut Window,
    cx: &mut App,
) {
    input.update(cx, |input, cx| {
        input.set_value(value, window, cx);
        input.set_selected_range(cursor..cursor, cx);
    });
}

impl Workbench {
    /// Turn what is typed as a shortcode in `input` into its emoji, and suggest some on the way.
    pub(super) fn watch_emoji(input: &Entity<InputState>, window: &Window, cx: &mut Context<Self>) {
        cx.subscribe_in(input, window, |this, input, event, window, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let (value, cursor) = {
                let input = input.read(cx);
                (input.value(), input.cursor())
            };
            if let Some(completed) = emoji::completed(&value, cursor) {
                put(input, completed, window, cx);
            }
            let found = emoji::typed(&value, cursor)
                .map(|(_, query)| emoji::search(&query, emoji::SUGGESTED))
                .filter(|found| !found.is_empty());
            this.sidebar.emoji.suggested = found.map(|found| (input.clone(), found));
            cx.notify();
        })
        .detach();
    }

    /// Take a suggestion for what is typed in `input`; the first, when none is named. Whether there was one.
    pub(super) fn take_emoji(
        &mut self,
        input: &Entity<InputState>,
        chosen: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((field, found)) = &self.sidebar.emoji.suggested else {
            return false;
        };
        if field != input {
            return false;
        }
        let Some(emoji) = chosen.or_else(|| Some(found.first()?.0)) else {
            return false;
        };
        let (value, cursor) = (input.read(cx).value(), input.read(cx).cursor());
        let Some(accepted) = emoji::accepted(&value, cursor, emoji) else {
            return false;
        };
        put(input, accepted, window, cx);
        self.sidebar.emoji.suggested = None;
        cx.notify();
        true
    }

    fn toggle_emoji_picker(
        &mut self,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.sidebar.emoji.picker.take();
        if open.is_none_or(|(field, _)| field != input) {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search emoji…")));
            cx.subscribe(&search, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            search.update(cx, |search, cx| search.focus(window, cx));
            self.sidebar.emoji.picker = Some((input, search));
        }
        cx.notify();
    }

    fn pick_emoji(
        &mut self,
        input: &Entity<InputState>,
        emoji: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (value, selection) = (input.read(cx).value(), input.read(cx).selected_range());
        put(input, emoji::inserted(&value, selection, emoji), window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.sidebar.emoji.picker = None;
        cx.notify();
    }

    fn emoji_grid(
        input: &Entity<InputState>,
        search: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> Div {
        let query = search.read(cx).value();
        let shown: Vec<&'static str> = if query.trim().is_empty() {
            emoji::DEFAULTS.to_vec()
        } else {
            let found = emoji::search(&query, FOUND);
            found.into_iter().map(|(emoji, _)| emoji).collect()
        };
        let none = shown.is_empty().then(|| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr("No emoji found."))
        });
        let cells = shown.into_iter().enumerate().map(|(at, emoji)| {
            let input = input.clone();
            div()
                .id(("emoji", at))
                .debug_selector(move || format!("emoji-{at}"))
                .w_8()
                .flex()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|cell| cell.bg(cx.theme().accent))
                .child(emoji)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_emoji(&input, emoji, window, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(Input::new(search))
            .child(div().flex().flex_wrap().children(cells))
            .children(none)
    }

    /// A name field with its emoji button, and what is open under it.
    pub(super) fn emoji_input(&self, input: &Entity<InputState>, cx: &Context<Self>) -> Div {
        let toggled = input.clone();
        let button = div()
            .id("emoji-button")
            .debug_selector(|| "emoji-button".to_owned())
            .px_1()
            .cursor_pointer()
            .child(Icon::new(IconName::FaceSlightlySmiling).size_4())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_emoji_picker(toggled.clone(), window, cx);
            }));
        let picker = self.sidebar.emoji.picker.as_ref();
        let picker = picker.filter(|(field, _)| field == input);
        let suggested = self.sidebar.emoji.suggested.as_ref();
        let suggestions = suggested
            .filter(|(field, _)| field == input)
            .map(|(_, found)| {
                let rows = found.iter().enumerate().map(|(at, &(emoji, shortcode))| {
                    let input = input.clone();
                    div()
                        .id(("shortcode", at))
                        .px_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(at == 0, |row| row.bg(cx.theme().accent))
                        .child(format!("{emoji}  :{shortcode}:"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.take_emoji(&input, Some(emoji), window, cx);
                        }))
                });
                div().flex().flex_col().children(rows)
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(input)))
                    .child(button),
            )
            .children(suggestions)
            .children(picker.map(|(_, search)| Self::emoji_grid(input, search, cx)))
    }
}
