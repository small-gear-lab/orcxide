// Finding in the preview, its words and its keys follow Orca (https://github.com/stablyai/orca), commit 482c3f76:
// src/renderer/src/components/editor/markdown-preview/search/MarkdownPreviewSearchBar.tsx.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The bar that searches a Markdown preview.

use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::text::{RangeHighlight, TextViewState};
use gpui_kit::*;

use super::super::Workbench;
use super::super::dialog::button;
use crate::i18n::tr;
use crate::layout::Id;

pub(super) struct Search {
    input: Entity<InputState>,
    sought: String,
    found: Vec<Range<usize>>,
    at: usize,
    _events: Subscription,
}

/// Where `sought` is in `text`, whatever the case of the letters.
fn matches(text: &str, sought: &str) -> Vec<Range<usize>> {
    let sought: Vec<char> = sought.chars().flat_map(char::to_lowercase).collect();
    let mut found = Vec::new();
    let mut from = 0;
    while !sought.is_empty() && from < text.len() {
        let mut wanted = sought.iter();
        let mut end = None;
        for (at, c) in text[from..].char_indices() {
            if !c.to_lowercase().all(|c| wanted.next() == Some(&c)) {
                break;
            }
            if wanted.len() == 0 {
                end = Some(from + at + c.len_utf8());
                break;
            }
        }
        if let Some(end) = end {
            found.push(from..end);
            from = end;
        } else {
            from += text[from..].chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

impl Search {
    /// Mark what is found in the preview, and bring the current one into view.
    pub(super) fn show(&mut self, state: &Entity<TextViewState>, cx: &mut Context<Workbench>) {
        let sought = self.input.read(cx).value().to_string();
        let text = state.read(cx).rendered_text();
        self.found = matches(text.as_str(), &sought);
        // Enter also says that the field changed: only other words start over.
        if sought != self.sought {
            self.at = 0;
            self.sought = sought;
        }
        self.at = self.at.min(self.found.len().saturating_sub(1));
        let theme = cx.theme();
        let (other, current) = (theme.warning.opacity(0.35), theme.warning.opacity(0.8));
        let marks: Vec<_> = self
            .found
            .iter()
            .enumerate()
            .map(|(at, range)| {
                let color = if at == self.at { current } else { other };
                RangeHighlight::new(range.clone(), color)
            })
            .collect();
        let shown = self.found.get(self.at).cloned();
        state.update(cx, |state, cx| {
            // A document that has no marks to take stays as it is.
            let _ = state.set_range_highlights(marks, cx);
            if let Some(range) = shown {
                let _ = state.reveal_range(range, cx);
            }
        });
    }

    fn said(&self, cx: &App) -> String {
        if self.found.is_empty() && !self.input.read(cx).value().is_empty() {
            return tr("No results").to_owned();
        }
        let at = if self.found.is_empty() {
            0
        } else {
            self.at + 1
        };
        format!("{at}/{}", self.found.len())
    }
}

impl Workbench {
    /// Change the search of the preview of the tab `id` and mark what it finds.
    fn search_preview(&mut self, id: Id, cx: &mut Context<Self>, change: impl FnOnce(&mut Search)) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        let Some(reading) = file.and_then(|file| file.reading.as_mut()) else {
            return;
        };
        if let Some(search) = &mut reading.search {
            change(search);
            search.show(&reading.state, cx);
            cx.notify();
        }
    }

    fn step_preview(&mut self, id: Id, forward: bool, cx: &mut Context<Self>) {
        self.search_preview(id, cx, |search| {
            let count = search.found.len().max(1);
            search.at = (search.at + if forward { 1 } else { count - 1 }) % count;
        });
    }

    /// Open the bar of the preview, or take what is typed back to it.
    pub(super) fn open_preview_search(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        let Some(reading) = file.and_then(|file| file.reading.as_mut()) else {
            return;
        };
        let search = reading.search.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find in preview")));
            let events =
                cx.subscribe_in(&input, window, move |this, _, event, _, cx| match event {
                    InputEvent::Change => this.search_preview(id, cx, |_| {}),
                    InputEvent::PressEnter { shift, .. } => this.step_preview(id, !*shift, cx),
                    _ => {}
                });
            Search {
                input,
                sought: String::new(),
                found: Vec::new(),
                at: 0,
                _events: events,
            }
        });
        search.input.update(cx, |input, cx| {
            input.focus(window, cx);
            let all = input.value().len();
            input.set_selected_range(0..all, cx);
        });
        cx.notify();
    }

    fn close_preview_search(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(reading) = file.and_then(|file| file.reading.as_mut()) {
            reading.search = None;
            reading
                .state
                .update(cx, TextViewState::clear_range_highlights);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn preview_search_bar(
        id: Id,
        search: &Search,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let step = |name: &'static str, label: &'static str, forward: bool| {
            button(name, tr(label), false, cx)
                .debug_selector(move || name.to_owned())
                .on_click(cx.listener({
                    let input = search.input.clone();
                    move |this, _, window, cx| {
                        // The keys stay with what is typed, so that Escape closes the bar.
                        input.update(cx, |input, cx| input.focus(window, cx));
                        this.step_preview(id, forward, cx);
                    }
                }))
        };
        div()
            .debug_selector(|| "preview-search".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .on_action(cx.listener(move |this, _: &Escape, window, cx| {
                this.close_preview_search(id, window, cx);
            }))
            .child(div().w_64().child(Input::new(&search.input)))
            .child(
                div()
                    .debug_selector({
                        let said = search.said(cx);
                        move || format!("preview-found-{said}")
                    })
                    .child(search.said(cx)),
            )
            .child(step("preview-previous", "Previous match", false))
            .child(step("preview-next", "Next match", true))
            .child(
                button("preview-close", "✕", false, cx)
                    .debug_selector(|| "preview-close".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_preview_search(id, window, cx);
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn words_are_found_in_any_case() {
        assert_eq!(matches("Ab ab aB", "AB"), [0..2, 3..5, 6..8]);
        assert_eq!(matches("aaa", "aa").len(), 1);
        assert_eq!(matches("ÄÖ äö", "äö"), [0..4, 5..9]);
        assert_eq!(matches("abc", "").len(), 0);
    }
}
