//! Searching the text of a workspace.

use crate::i18n::tr;
use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::{Hit, search};

use super::{Overlay, Workbench};

/// The search that is shown.
pub(super) struct Search {
    root: PathBuf,
    input: Entity<InputState>,
    /// What was searched for last.
    query: String,
    pub(super) hits: Vec<Hit>,
    said: Option<SharedString>,
    _events: Subscription,
}

impl Workbench {
    pub(super) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Search);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Search) {
            let root = self
                .workspace()
                .path
                .clone()
                .or_else(|| self.active_view()?.read(cx).working_directory());
            let Some(root) = root else {
                self.overlay = None;
                return;
            };
            // What was found before is still there when it is opened again.
            if self.search.as_ref().is_none_or(|s| s.root != root) {
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search in the files")));
                let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.run_search(window, cx);
                    }
                });
                self.search = Some(Search {
                    root,
                    input,
                    query: String::new(),
                    hits: Vec::new(),
                    said: None,
                    _events: events,
                });
            }
        }
        self.focus_active(window, cx);
    }

    pub(super) fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.search {
            search.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn run_search(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.search else {
            return;
        };
        let query = shown.input.read(cx).value().to_string();
        shown.query.clone_from(&query);
        shown.said = Some(tr("Searching…").into());
        let root = shown.root.clone();
        cx.notify();
        let searching = cx.background_spawn({
            let (root, query) = (root.clone(), query.clone());
            async move { search(&root, &query) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = searching.await;
            let _ = this.update(cx, |this, cx| {
                // A later search has the say.
                let Some(shown) = this
                    .search
                    .as_mut()
                    .filter(|s| s.root == root && s.query == query)
                else {
                    return;
                };
                match found {
                    Ok(hits) => {
                        shown.said = hits.is_empty().then(|| tr("Nothing was found").into());
                        shown.hits = hits;
                    }
                    Err(error) => shown.said = Some(error.to_string().into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line)) = self.search.as_ref().and_then(|s| {
            let hit = s.hits.get(index)?;
            Some((s.root.join(&hit.path), hit.line))
        }) else {
            return;
        };
        self.view_file_at(&path, Some(line), None, window, cx);
    }

    pub(super) fn search_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(shown) = &self.search else {
            return div().into_any_element();
        };
        let hits = shown.hits.iter().enumerate().map(|(index, hit)| {
            div()
                .id(("hit", index))
                .flex()
                .gap_3()
                .whitespace_nowrap()
                .child(
                    div()
                        .opacity(0.6)
                        .child(format!("{}:{}", hit.path, hit.line)),
                )
                .child(hit.text.clone())
                .on_click(cx.listener(move |this, _, window, cx| this.open_hit(index, window, cx)))
        });
        div()
            .id("search")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .text_sm()
            .child(Input::new(&shown.input))
            .children(shown.said.clone())
            .child(
                div()
                    .id("hits")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .children(hits),
            )
            .into_any_element()
    }
}
