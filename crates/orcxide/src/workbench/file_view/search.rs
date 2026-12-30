// The bar that finds and replaces in a file, its keys and its texts follow the find widget of monaco-editor 0.55.1
// (https://github.com/microsoft/monaco-editor), as Orca sets it up:
//   esm/vs/editor/contrib/find/browser/findController.js, findModel.js, findWidget.js
//   Orca's src/renderer/src/components/editor/monaco/monaco-find-options.ts, commit 16eda7de0
// Copyright (c) 2016 - present Microsoft Corporation, MIT License: see licenses/monaco-editor-MIT.txt.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.

//! Find and replace in the source of a file: as a text or a regular expression, in all of it or in what is selected.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    EditorState, Input, InputEvent, InputState, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle, Rope,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::find_text::{self, LIMIT, Options, Query};

use super::super::Workbench;
use super::{Content, FileView, Look, unchanged};
use crate::i18n::{tr, trf};
use crate::layout::Id;

/// A switch of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    Case,
    Word,
    Regex,
    InSelection,
}

pub(in crate::workbench) struct Search {
    /// The editor that is searched.
    editor: Entity<EditorState>,
    sought: Entity<InputState>,
    replacement: Entity<InputState>,
    pub(super) open: bool,
    replacing: bool,
    options: Options,
    /// The part that "Find in Selection" searches.
    scope: Option<Range<usize>>,
    matches: Vec<Range<usize>>,
    /// The text, and what was sought in which part of it, that `matches` are of.
    seen: Option<(Rope, String, Options, Option<Range<usize>>)>,
    marks: RangeDecorationCollection,
    _events: [Subscription; 3],
}

impl Search {
    /// What stands beside the field: which match of how many.
    fn said(&self, cx: &App) -> String {
        if self.matches.is_empty() {
            return tr("No results").to_owned();
        }
        let selected = self.editor.read(cx).selected_range();
        let at = self.matches.iter().position(|found| *found == selected);
        let at = at.map_or_else(|| "?".to_owned(), |at| (at + 1).to_string());
        let mut count = self.matches.len().to_string();
        if self.matches.len() >= LIMIT {
            count.push('+');
        }
        trf("{} of {}", &[&at, &count])
    }

    fn query(&self, cx: &App) -> Option<Query> {
        Query::new(&self.sought.read(cx).value(), self.options)
    }

    const fn switched(&self, switch: Switch) -> bool {
        match switch {
            Switch::Case => self.options.case,
            Switch::Word => self.options.word,
            Switch::Regex => self.options.regex,
            Switch::InSelection => self.scope.is_some(),
        }
    }
}

fn button(name: &'static str, icon: IconName, label: &'static str) -> Button {
    Button::new(name)
        .debug_selector(move || name.to_owned())
        .ghost()
        .xsmall()
        .icon(icon)
        .tooltip(tr(label))
}

fn field(input: &Entity<InputState>, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().input)
        .child(Input::new(input).small().appearance(false))
}

/// A text as a regular expression that stands for it.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if "\\^$.|?*+()[]{}".contains(character) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

impl Workbench {
    fn file_search(&mut self, id: Id) -> Option<&mut Search> {
        self.files
            .iter_mut()
            .find(|file| file.id == id)?
            .search
            .as_deref_mut()
    }

    /// The bar of the file that is shown, while it is open over its source.
    fn open_search_id(&self) -> Option<Id> {
        let file = self.file()?;
        let open = file.search.as_ref().is_some_and(|search| search.open);
        (open && file.look == Look::Source).then_some(file.id)
    }

    fn new_file_search(
        id: Id,
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Box<Search> {
        let sought = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find")));
        let replacement = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Replace")));
        let marks = editor.update(cx, |editor, cx| {
            editor.create_range_decorations_collection(Vec::new(), cx)
        });
        let events = [
            cx.subscribe_in(&sought, window, move |this, _, event, _, cx| match event {
                InputEvent::Change => this.search_again(id, true, cx),
                InputEvent::PressEnter { shift, .. } => this.search_step(id, !*shift, cx),
                _ => {}
            }),
            cx.subscribe_in(&replacement, window, move |this, _, event, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.replace_found(id, window, cx);
                }
            }),
            cx.observe(&editor, move |this, _, cx| this.search_again(id, false, cx)),
        ];
        Box::new(Search {
            editor,
            sought,
            replacement,
            open: false,
            replacing: false,
            options: Options::default(),
            scope: None,
            matches: Vec::new(),
            seen: None,
            marks,
            _events: events,
        })
    }

    /// Give the bar that was open to the new editor of a file that was read again.
    pub(super) fn carry_search(
        &mut self,
        id: Id,
        searched: &Search,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let Content::Text { editor, .. } = &file.content else {
            return;
        };
        let mut search = Self::new_file_search(id, editor.clone(), window, cx);
        search.open = searched.open;
        search.replacing = searched.replacing;
        search.options = searched.options;
        for (to, from) in [
            (&search.sought, &searched.sought),
            (&search.replacement, &searched.replacement),
        ] {
            let text = from.read(cx).value();
            to.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.search = Some(search);
        }
        self.search_again(id, false, cx);
    }

    /// Open the bar over the source of the file that is shown, or take what is selected into it.
    pub(super) fn open_file_search(
        &mut self,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file() else {
            return;
        };
        let Content::Text { editor, .. } = &file.content else {
            return;
        };
        let (id, editor) = (file.id, editor.clone());
        if file
            .search
            .as_ref()
            .is_none_or(|search| search.editor != editor)
        {
            let search = Self::new_file_search(id, editor.clone(), window, cx);
            if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
                file.search = Some(search);
            }
        }
        let state = editor.read(cx);
        let selected = state.selected_range();
        // Only a selection inside one line is taken as what is sought.
        let seed = Some(state.value()[selected].to_owned())
            .filter(|text| !text.is_empty() && !text.contains('\n'));
        // As Monaco, Replace from the find field leaves what is sought and goes to the other field.
        let from_find = replace
            && self.file_search(id).is_some_and(|search| {
                search.open && search.sought.focus_handle(cx).is_focused(window)
            });
        let seed = seed.filter(|_| !from_find);
        let seeded = seed.is_some();
        let Some(search) = self.file_search(id) else {
            return;
        };
        search.open = true;
        search.replacing |= replace;
        search.seen = None;
        let (sought, replacement) = (search.sought.clone(), search.replacement.clone());
        if let Some(seed) = seed {
            let seed = if search.options.regex {
                escaped(&seed)
            } else {
                seed
            };
            sought.update(cx, |input, cx| input.set_value(seed, window, cx));
        }
        // Replace goes to the field that is still to be filled in.
        let typed_in = if replace && (from_find || seeded) {
            replacement
        } else {
            sought
        };
        typed_in.update(cx, |input, cx| {
            input.focus(window, cx);
            let all = input.value().len();
            input.set_selected_range(0..all, cx);
        });
        // What is selected stays so until something is typed or stepped to: it may be what is to be searched in.
        self.search_again(id, false, cx);
    }

    fn close_file_search(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.file_search(id) else {
            return;
        };
        search.open = false;
        search.scope = None;
        search.matches.clear();
        search.seen = None;
        search.marks.clear(cx);
        let editor = search.editor.clone();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        cx.notify();
    }

    /// Search again when the text or what is sought changed. With `reveal`, select the match at or after the caret.
    fn search_again(&mut self, id: Id, reveal: bool, cx: &mut Context<Self>) {
        let color = cx.theme().warning.opacity(0.3);
        let around = cx.theme().info.opacity(0.1);
        let Some(search) = self.file_search(id).filter(|search| search.open) else {
            return;
        };
        cx.notify();
        let editor = search.editor.clone();
        let text = editor.read(cx).text().clone();
        let sought = search.sought.read(cx).value().to_string();
        if let Some((seen, ..)) = &search.seen
            && !unchanged(seen, &text)
            && let Some(scope) = &search.scope
        {
            search.scope = Some(find_text::followed(
                scope,
                &seen.to_string(),
                &text.to_string(),
            ));
        }
        let same = search
            .seen
            .as_ref()
            .is_some_and(|(seen, what, options, scope)| {
                unchanged(seen, &text)
                    && *what == sought
                    && *options == search.options
                    && *scope == search.scope
            });
        if same {
            return;
        }
        let whole = editor.read(cx).value();
        search.matches = search.query(cx).map_or_else(Vec::new, |query| {
            let part = search.scope.clone().unwrap_or(0..whole.len());
            query.matches(&whole, part)
        });
        search.seen = Some((text, sought, search.options, search.scope.clone()));
        let marked = |range: Range<usize>, color| {
            RangeDecoration::new(range)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(color)
        };
        let marks = (search.scope.clone().into_iter())
            .map(|scope| marked(scope, around))
            .chain(
                search
                    .matches
                    .iter()
                    .map(|found| marked(found.clone(), color)),
            )
            .collect();
        search.marks.set(marks, cx);
        if reveal {
            let at = editor.read(cx).selected_range().start;
            let found = (search.matches.iter().find(|found| found.start >= at))
                .or_else(|| search.matches.first())
                .cloned();
            if let Some(found) = found {
                editor.update(cx, |editor, cx| editor.set_selected_range(found, cx));
            }
        }
    }

    /// Select the next match, or the one before.
    fn search_step(&mut self, id: Id, forward: bool, cx: &mut Context<Self>) {
        self.search_again(id, false, cx);
        let Some(search) = self.file_search(id) else {
            return;
        };
        let editor = search.editor.clone();
        let selected = editor.read(cx).selected_range();
        let at = if forward {
            find_text::after(&search.matches, &selected)
        } else {
            find_text::before(&search.matches, &selected)
        };
        if let Some(found) = at.and_then(|at| search.matches.get(at)).cloned() {
            editor.update(cx, |editor, cx| editor.set_selected_range(found, cx));
        }
        cx.notify();
    }

    /// Put a cursor on every match.
    fn select_all_found(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.search_again(id, false, cx);
        let Some(search) = self
            .file_search(id)
            .filter(|search| !search.matches.is_empty())
        else {
            return;
        };
        let editor = search.editor.clone();
        let mut selections: Vec<(Range<usize>, bool)> = (search.matches.iter())
            .map(|found| (found.clone(), false))
            .collect();
        // What is selected stays the one that the view follows.
        let selected = editor.read(cx).selected_range();
        if let Some(at) = search.matches.iter().position(|found| *found == selected) {
            selections.swap(0, at);
        }
        editor.update(cx, |editor, cx| {
            editor.set_selections(selections, cx);
            editor.focus(window, cx);
        });
    }

    /// Replace the match that is selected and go on to the next; select the next one where none is.
    fn replace_found(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.search_again(id, false, cx);
        let Some(search) = self.file_search(id) else {
            return;
        };
        let editor = search.editor.clone();
        let selected = editor.read(cx).selected_range();
        if !editor.read(cx).is_replaceable() || !search.matches.contains(&selected) {
            self.search_step(id, true, cx);
            return;
        }
        let Some(query) = search.query(cx) else {
            return;
        };
        let replacement = search.replacement.read(cx).value();
        let whole = editor.read(cx).value();
        let part = search.scope.clone().unwrap_or(0..whole.len());
        let found = query.replacements(&whole, part, &replacement);
        let Some((range, written)) = found.into_iter().find(|(range, _)| *range == selected) else {
            return;
        };
        let end = range.start + written.len();
        editor.update(cx, |editor, cx| {
            editor.replace(written, window, cx);
            editor.set_selected_range(end..end, cx);
        });
        self.search_again(id, true, cx);
    }

    /// Replace every match, as one step to undo.
    fn replace_all_found(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.search_again(id, false, cx);
        let Some(search) = self.file_search(id) else {
            return;
        };
        let editor = search.editor.clone();
        let Some(query) = search
            .query(cx)
            .filter(|_| editor.read(cx).is_replaceable())
        else {
            return;
        };
        let replacement = search.replacement.read(cx).value();
        let whole = editor.read(cx).value();
        let part = search.scope.clone().unwrap_or(0..whole.len());
        let found = query.replacements(&whole, part, &replacement);
        let (Some((first, _)), Some((last, _))) = (found.first(), found.last()) else {
            return;
        };
        let span = first.start..last.end;
        let mut written = String::new();
        let mut at = span.start;
        for (range, replaced) in &found {
            written.push_str(&whole[at..range.start]);
            written.push_str(replaced);
            at = range.end;
        }
        // The caret stays with its text.
        let caret = editor.read(cx).selected_range().start;
        let changed = format!("{}{written}{}", &whole[..span.start], &whole[span.end..]);
        let caret = find_text::followed(&(caret..caret), &whole, &changed).start;
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(span, cx);
            editor.replace(written, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
        self.search_again(id, false, cx);
    }

    fn switch_search(&mut self, id: Id, switch: Switch, cx: &mut Context<Self>) {
        let Some(search) = self.file_search(id) else {
            return;
        };
        match switch {
            Switch::Case => search.options.case = !search.options.case,
            Switch::Word => search.options.word = !search.options.word,
            Switch::Regex => search.options.regex = !search.options.regex,
            Switch::InSelection if search.scope.is_some() => search.scope = None,
            Switch::InSelection => {
                let editor = search.editor.read(cx);
                let selected = editor.selected_range();
                search.scope = find_text::scope(&editor.value(), selected);
            }
        }
        self.search_again(id, false, cx);
    }

    /// The keys of the bar, wherever in the view of its file they are pressed. Whether this was one.
    pub(super) fn search_key(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.open_search_id() else {
            return false;
        };
        let held = stroke.modifiers;
        let alt = held.alt && !held.control && !held.shift && !held.platform;
        let shift = !held.alt && !held.control && !held.platform && held.shift;
        match stroke.key.as_str() {
            "c" if alt => self.switch_search(id, Switch::Case, cx),
            "w" if alt => self.switch_search(id, Switch::Word, cx),
            "r" if alt => self.switch_search(id, Switch::Regex, cx),
            "l" if alt => self.switch_search(id, Switch::InSelection, cx),
            "f3" if !held.modified() => self.search_step(id, true, cx),
            "f3" if shift => self.search_step(id, false, cx),
            "enter" if alt => self.select_all_found(id, window, cx),
            "enter" if held.control && held.alt && !held.shift => {
                self.replace_all_found(id, window, cx);
            }
            _ => return false,
        }
        true
    }

    /// Escape in the bar or in the source under it.
    pub(super) fn escape_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.open_search_id() else {
            return false;
        };
        self.close_file_search(id, window, cx);
        true
    }

    /// Go from the find field `onward` to the replace field, or back.
    pub(super) fn tab_in_bar(
        &mut self,
        onward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.open_search_id() else {
            return false;
        };
        let Some(search) = self.file_search(id).filter(|search| search.replacing) else {
            return false;
        };
        let (from, to) = if onward {
            (&search.sought, &search.replacement)
        } else {
            (&search.replacement, &search.sought)
        };
        if !from.focus_handle(cx).is_focused(window) {
            return false;
        }
        to.clone().update(cx, |input, cx| input.focus(window, cx));
        true
    }

    /// Replace the match that is selected, or `all` of them, where the bar is open.
    pub(super) fn replace_in_bar(
        &mut self,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.open_search_id() else {
            return false;
        };
        if all {
            self.replace_all_found(id, window, cx);
        } else {
            self.replace_found(id, window, cx);
        }
        true
    }

    /// The bar over the source, while it is open.
    pub(super) fn search_bar(file: &FileView, cx: &Context<Self>) -> Option<Div> {
        let search = file.search.as_deref().filter(|search| search.open)?;
        if file.look != Look::Source {
            return None;
        }
        let id = file.id;
        let replaceable = search.editor.read(cx).is_replaceable();
        let toggle = replaceable.then(|| {
            let icon = if search.replacing {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            button("search-toggle-replace", icon, "Toggle Replace").on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(search) = this.file_search(id) {
                        search.replacing = !search.replacing;
                        cx.notify();
                    }
                },
            ))
        });
        let replaced = (search.replacing && replaceable).then(|| Self::replace_row(id, search, cx));
        Some(
            div()
                .absolute()
                .top_0()
                .right_4()
                .w(px(480.0))
                .max_w_full()
                .occlude()
                .flex()
                .items_start()
                .gap_1()
                .p_1()
                .rounded_b_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_md()
                .children(toggle)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(Self::find_row(id, search, cx))
                        .children(replaced),
                ),
        )
    }

    /// What is sought, how, and the steps among what was found.
    fn find_row(id: Id, search: &Search, cx: &Context<Self>) -> Div {
        let switch = |name: &'static str, icon: IconName, label: &'static str, switch: Switch| {
            button(name, icon, label)
                .selected(search.switched(switch))
                .on_click(cx.listener(move |this, _, _, cx| this.switch_search(id, switch, cx)))
        };
        let step = |name: &'static str, icon: IconName, label: &'static str, forward: bool| {
            button(name, icon, label)
                .disabled(search.matches.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| this.search_step(id, forward, cx)))
        };
        let nothing_selected =
            search.scope.is_none() && search.editor.read(cx).selected_range().is_empty();
        let invalid = !search.sought.read(cx).value().is_empty() && search.query(cx).is_none();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                field(&search.sought, cx)
                    .when(invalid, |field| field.border_color(cx.theme().danger)),
            )
            .child(switch(
                "search-case",
                IconName::CaseSensitive,
                "Match Case (Alt+C)",
                Switch::Case,
            ))
            .child(switch(
                "search-word",
                IconName::WholeWord,
                "Match Whole Word (Alt+W)",
                Switch::Word,
            ))
            .child(switch(
                "search-regex",
                IconName::Regex,
                "Use Regular Expression (Alt+R)",
                Switch::Regex,
            ))
            .child(
                div()
                    .debug_selector(|| "search-count".to_owned())
                    .min_w_16()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(search.said(cx)),
            )
            .child(step(
                "search-previous",
                IconName::ArrowUp,
                "Previous Match (Shift+Enter)",
                false,
            ))
            .child(step(
                "search-next",
                IconName::ArrowDown,
                "Next Match (Enter)",
                true,
            ))
            .child(
                switch(
                    "search-in-selection",
                    IconName::SquareDashedText,
                    "Find in Selection (Alt+L)",
                    Switch::InSelection,
                )
                .disabled(nothing_selected),
            )
            .child(
                button("search-close", IconName::X, "Close (Escape)").on_click(
                    cx.listener(move |this, _, window, cx| this.close_file_search(id, window, cx)),
                ),
            )
    }

    fn replace_row(id: Id, search: &Search, cx: &Context<Self>) -> Div {
        let none = search.matches.is_empty();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(field(&search.replacement, cx))
            .child(
                button("search-replace", IconName::Replace, "Replace (Enter)")
                    .disabled(none)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.replace_found(id, window, cx);
                    })),
            )
            .child(
                button(
                    "search-replace-all",
                    IconName::ReplaceAll,
                    "Replace All (Ctrl+Alt+Enter)",
                )
                .disabled(none)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.replace_all_found(id, window, cx);
                })),
            )
    }
}
