// The options of the search, its fields, the matches grouped by their file, and searching while typing follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/right-sidebar/file-explorer/content-search/SearchQueryRow.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/content-search/SearchFilters.tsx
//   src/renderer/src/components/right-sidebar/file-explorer/content-search/search-rows.ts
//   src/renderer/src/components/right-sidebar/file-explorer/content-search/useFileSearchRunner.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Searching the text of a workspace.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{HITS, Hit, Query, search, search_with};

use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};

/// How long the typing rests before it is searched for.
const REST: Duration = Duration::from_millis(300);

/// Which of the ways to match are on.
#[derive(Clone, Copy, Default)]
pub(super) struct Matching {
    case: bool,
    word: bool,
    regex: bool,
}

/// The search that is shown.
pub(super) struct Search {
    root: PathBuf,
    /// The host that `root` is on; nothing for this machine.
    host: Option<String>,
    input: Entity<InputState>,
    include: Entity<InputState>,
    exclude: Entity<InputState>,
    matching: Matching,
    /// The fields of what to include and to exclude are shown.
    details: bool,
    /// What was searched for last.
    query: Query,
    pub(super) hits: Vec<Hit>,
    /// The files whose matches are folded away.
    folded: BTreeSet<String>,
    said: Option<SharedString>,
    scroll: UniformListScrollHandle,
    /// The search that waits for the typing to rest.
    resting: Option<Task<()>>,
    _events: [Subscription; 3],
}

/// A row of the results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Row {
    /// A file, and how many of its lines match.
    File { path: String, count: usize },
    /// Which of the hits.
    Hit(usize),
}

/// The hits grouped by their file, which follow each other.
pub(super) fn rows(hits: &[Hit], folded: &BTreeSet<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut at = 0;
    for file in hits.chunk_by(|a, b| a.path == b.path) {
        let path = file[0].path.clone();
        let shown = !folded.contains(&path);
        rows.push(Row::File {
            path,
            count: file.len(),
        });
        if shown {
            rows.extend((at..at + file.len()).map(Row::Hit));
        }
        at += file.len();
    }
    rows
}

/// The menu of a row, as in Orca's `CombinedSearchRowView.tsx`: a file gives its path, a match its path and line.
fn copying(label: &'static str, text: String, menu: PopupMenu) -> PopupMenu {
    menu.item(PopupMenuItem::new(tr(label)).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    }))
}

impl Search {
    fn typed(&self, cx: &App) -> Query {
        let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Query {
            text: value(&self.input),
            case_sensitive: self.matching.case,
            whole_word: self.matching.word,
            regex: self.matching.regex,
            include: value(&self.include),
            exclude: value(&self.exclude),
        }
    }
}

impl Workbench {
    pub(super) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Asked before the search is put over it.
        let remote = self.host_workspace();
        self.toggle_overlay(Overlay::Search);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Search) {
            let (host, root) = remote.unzip();
            let root = root
                .or_else(|| self.workspace().path.clone())
                .or_else(|| self.active_view()?.read(cx).working_directory());
            let Some(root) = root else {
                self.overlay = None;
                return;
            };
            // What was found before is still there when it is opened again.
            if (self.search.as_ref()).is_none_or(|s| s.root != root || s.host != host) {
                self.search = Some(Self::new_search(host, root, window, cx));
            }
        }
        self.focus_active(window, cx);
    }

    fn new_search(
        host: Option<String>,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Search {
        let mut field = |placeholder: &'static str| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr(placeholder)));
            let events =
                cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.run_search(window, cx),
                    InputEvent::Change => this.search_when_quiet(window, cx),
                    _ => {}
                });
            (input, events)
        };
        let (input, typed) = field("Search in the files");
        let (include, included) = field("files to include");
        let (exclude, excluded) = field("files to exclude");
        Search {
            root,
            host,
            input,
            include,
            exclude,
            matching: Matching::default(),
            details: false,
            query: Query::default(),
            hits: Vec::new(),
            folded: BTreeSet::new(),
            said: None,
            scroll: UniformListScrollHandle::new(),
            resting: None,
            _events: [typed, included, excluded],
        }
    }

    pub(super) fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.search {
            search.input.update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// The search, narrowed to what `include` names.
    pub(super) fn find_in_folder(
        &mut self,
        include: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Search) {
            self.toggle_search(window, cx);
        }
        let Some(shown) = &mut self.search else {
            return;
        };
        shown.details = true;
        shown
            .include
            .update(cx, |input, cx| input.set_value(include, window, cx));
        self.focus_search(window, cx);
        self.run_search(window, cx);
    }

    fn search_when_quiet(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(shown) = &mut self.search else {
            return;
        };
        shown.resting = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let typed = this.search.as_ref().map(|shown| shown.typed(cx));
                // Return may have searched for it already.
                if typed != this.search.as_ref().map(|shown| shown.query.clone()) {
                    this.run_search(window, cx);
                }
            });
        }));
    }

    fn run_search(&mut self, window: &Window, cx: &mut Context<Self>) {
        let host = self.search.as_ref().and_then(|s| s.host.clone());
        let git = host.as_deref().and_then(|host| self.git_of(host));
        let Some(shown) = &mut self.search else {
            return;
        };
        let query = shown.typed(cx);
        shown.query.clone_from(&query);
        shown.said = Some(tr("Searching…").into());
        let root = shown.root.clone();
        cx.notify();
        let searching = cx.background_spawn({
            let (root, query) = (root.clone(), query.clone());
            async move {
                match git {
                    Some(git) => search_with(&git, &root, &query),
                    // What is on a host is not searched for here.
                    None if host.is_some() => Ok(Vec::new()),
                    None => search(&root, &query),
                }
            }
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
                        shown.said = summary(&hits, &query);
                        shown.hits = hits;
                        shown.folded.clear();
                    }
                    Err(error) => {
                        shown.said = Some(error.to_string().into());
                        shown.hits.clear();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_hit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((host, root, file, line, column)) = self.search.as_ref().and_then(|s| {
            let hit = s.hits.get(index)?;
            Some((
                s.host.clone(),
                s.root.clone(),
                hit.path.clone(),
                hit.line,
                hit.column,
            ))
        }) else {
            return;
        };
        match host {
            Some(host) => {
                self.open_host_file((host, root), file, Some((line, column)), window, cx);
            }
            None => self.view_file_at(&root.join(file), Some(line), Some(column), window, cx),
        }
    }

    /// One of the ways to match, as a button that stays pressed.
    fn matching_button(
        (id, label, name): (&'static str, &'static str, &'static str),
        on: bool,
        flip: fn(&mut Matching),
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .flex_none()
            .px_1p5()
            .rounded_sm()
            .border_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .when(on, |this| this.bg(cx.theme().sidebar_accent))
            .when(!on, |this| this.text_color(cx.theme().muted_foreground))
            .child(label)
            .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(shown) = &mut this.search {
                    flip(&mut shown.matching);
                }
                this.run_search(window, cx);
                this.focus_search(window, cx);
            }))
    }

    fn query_row(shown: &Search, cx: &Context<Self>) -> Div {
        let Matching { case, word, regex } = shown.matching;
        let details = div()
            .id("search-details")
            .debug_selector(|| "search-details".to_owned())
            .flex_none()
            .px_1()
            .cursor_pointer()
            .child(Icon::new(IconName::Ellipsis).size_4())
            .tooltip(|window, cx| Tooltip::new(tr("Toggle search details")).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(shown) = &mut this.search {
                    shown.details = !shown.details;
                    cx.notify();
                }
            }));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(div().flex_1().child(Input::new(&shown.input)))
            .child(Self::matching_button(
                ("match-case", "Aa", "Match Case"),
                case,
                |m| m.case = !m.case,
                cx,
            ))
            .child(Self::matching_button(
                ("match-word", "ab", "Match Whole Word"),
                word,
                |m| m.word = !m.word,
                cx,
            ))
            .child(Self::matching_button(
                ("match-regex", ".*", "Use Regular Expression"),
                regex,
                |m| m.regex = !m.regex,
                cx,
            ))
            .child(details)
    }

    fn result_row(&self, row: &Row, at: usize, cx: &Context<Self>) -> AnyElement {
        let Some(shown) = &self.search else {
            return div().into_any_element();
        };
        let line = div()
            .id(("result", at))
            .flex()
            .items_center()
            .w_full()
            .h(px(24.))
            .gap_2()
            .whitespace_nowrap()
            .overflow_hidden()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent));
        match row {
            Row::File { path, count } => {
                let chevron = if shown.folded.contains(path) {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                let path = path.clone();
                let copied = path.clone();
                line.debug_selector(move || format!("result-{at}"))
                    .child(Icon::new(chevron).size_3())
                    .child(div().font_weight(FontWeight::MEDIUM).child(path.clone()))
                    .child(div().opacity(0.6).child(count.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(shown) = &mut this.search {
                            if !shown.folded.remove(&path) {
                                shown.folded.insert(path.clone());
                            }
                            cx.notify();
                        }
                    }))
                    .context_menu(move |menu, _, _| copying("Copy Path", copied.clone(), menu))
                    .into_any_element()
            }
            &Row::Hit(index) => {
                let Some(hit) = shown.hits.get(index) else {
                    return line.into_any_element();
                };
                let marked = HighlightStyle {
                    background_color: Some(cx.theme().warning.opacity(0.35)),
                    ..HighlightStyle::default()
                };
                let found = (!hit.found.is_empty()).then(|| (hit.found.clone(), marked));
                let place = format!("{}#L{}", hit.path, hit.line);
                line.debug_selector(move || format!("result-{at}"))
                    .pl_5()
                    .child(div().opacity(0.6).child(hit.line.to_string()))
                    .child(StyledText::new(hit.text.clone()).with_highlights(found))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_hit(index, window, cx)),
                    )
                    .context_menu(move |menu, _, _| copying("Copy Line Path", place.clone(), menu))
                    .into_any_element()
            }
        }
    }

    pub(super) fn search_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(shown) = &self.search else {
            return div().into_any_element();
        };
        let rows = rows(&shown.hits, &shown.folded);
        let results = uniform_list(
            "hits",
            rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|at| this.result_row(&rows[at], at, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&shown.scroll)
        .flex_1()
        .min_h_0();
        div()
            .id("search")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .text_sm()
            .child(Self::query_row(shown, cx))
            .children(shown.details.then(|| {
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .gap_1()
                    .child(Input::new(&shown.include))
                    .child(Input::new(&shown.exclude))
            }))
            .children(shown.said.clone())
            .child(results)
            .into_any_element()
    }
}

/// What is said above the results.
fn summary(hits: &[Hit], query: &Query) -> Option<SharedString> {
    if query.text.is_empty() {
        return None;
    }
    if hits.is_empty() {
        return Some(tr("Nothing was found").into());
    }
    let files = hits.chunk_by(|a, b| a.path == b.path).count().to_string();
    let count = hits.len().to_string();
    let mut said = trf("Results: {} · Files: {}", &[&count, &files]);
    if hits.len() >= HITS {
        said = format!("{said} · {}", trf("Only the first {} are shown", &[&count]));
    }
    Some(said.into())
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Hit, Row, rows};

    #[test]
    fn matches_are_grouped_by_file_and_fold_away() {
        let hit = |path: &str| Hit {
            path: path.to_owned(),
            line: 1,
            column: 1,
            text: String::new(),
            found: 0..0,
        };
        let hits = [hit("a"), hit("a"), hit("b")];
        let file = |path: &str, count| Row::File {
            path: path.to_owned(),
            count,
        };
        let shown = rows(&hits, &BTreeSet::from(["a".to_owned()]));
        assert_eq!(shown, [file("a", 2), file("b", 1), Row::Hit(2)]);
        assert_eq!(rows(&hits, &BTreeSet::new()).len(), 5);
    }
}
