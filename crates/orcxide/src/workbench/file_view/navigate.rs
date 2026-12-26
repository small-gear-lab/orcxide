//! Peek Definition, the list of references and the signature of the call that is being written, in the editor. The
//! names and the places of them are Monaco's, which Orca's editor is.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::input::{Escape, GoToDefinition, Rope};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Location, Signature, name_at};

use super::super::Workbench;
use super::{Content, FileView};
use crate::i18n::trf;
use crate::layout::Id;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        code_peek,
        [
            PeekDefinition,
            GoToReferences,
            TriggerParameterHints,
            PeekNext,
            PeekPrevious,
            PeekOpen,
            PeekClose
        ]
    );
}
pub(in crate::workbench) use keys::{GoToReferences, PeekDefinition, TriggerParameterHints};
use keys::{PeekClose, PeekNext, PeekOpen, PeekPrevious};

/// Where the list of places has the keys.
const PEEK: &str = "FilePeek";
/// The lines that are shown before and after the place that is chosen.
const BEFORE: usize = 4;
const AFTER: usize = 8;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", PeekNext, Some(PEEK)),
        KeyBinding::new("up", PeekPrevious, Some(PEEK)),
        KeyBinding::new("enter", PeekOpen, Some(PEEK)),
        KeyBinding::new("escape", PeekClose, Some(PEEK)),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Definitions,
    References,
}

/// The places that were found for a name, under the editor.
struct Peek {
    wanted: Wanted,
    name: String,
    places: Vec<Location>,
    /// The texts of the files of the places, as they were when these were found.
    texts: HashMap<PathBuf, Rc<str>>,
    chosen: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

/// What the editor of one file has open to go through its code.
#[derive(Default)]
pub(in crate::workbench) struct Navigation {
    peek: Option<Peek>,
    hint: Option<Signature>,
    /// The text when the cursor last moved, to tell typing from moving.
    text: Rope,
    finding: Option<Task<()>>,
    hinting: Option<Task<()>>,
}

impl Navigation {
    pub(super) fn of(text: &str) -> Self {
        Self {
            text: Rope::from(text),
            ..Self::default()
        }
    }
}

impl Workbench {
    fn navigation(&mut self, id: Id) -> Option<&mut Navigation> {
        self.files
            .iter_mut()
            .find(|file| file.id == id)
            .map(|file| &mut file.navigation)
    }

    /// Find the definitions of the name at the cursor, or the places that use it, and list them.
    fn peek(&mut self, references: bool, window: &Window, cx: &Context<Self>) {
        let wanted = if references {
            Wanted::References
        } else {
            Wanted::Definitions
        };
        let Some(file) = self.file() else {
            return;
        };
        let Content::Text {
            editor, document, ..
        } = &file.content
        else {
            return;
        };
        let (text, cursor) = {
            let editor = editor.read(cx);
            (editor.value().to_string(), editor.cursor())
        };
        let Some(name) = name_at(&text, cursor).map(|range| text[range].to_owned()) else {
            return;
        };
        let (id, path) = (file.id, file.path.clone());
        let found = match wanted {
            Wanted::Definitions => document.definitions(text.clone(), cursor, cx),
            Wanted::References => document.references(text.clone(), cursor, cx),
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let places = found.await;
            let read = cx.background_spawn(async move {
                let mut texts: HashMap<PathBuf, String> = HashMap::new();
                for place in &places {
                    if !texts.contains_key(&place.path) {
                        let held = if place.path == path {
                            text.clone()
                        } else {
                            std::fs::read_to_string(&place.path).unwrap_or_default()
                        };
                        texts.insert(place.path.clone(), held);
                    }
                }
                (places, texts)
            });
            let (places, texts) = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let focus = cx.focus_handle();
                let Some(navigation) = this.navigation(id) else {
                    return;
                };
                focus.focus(window, cx);
                navigation.hint = None;
                navigation.peek = Some(Peek {
                    wanted,
                    name,
                    places,
                    texts: texts
                        .into_iter()
                        .map(|(path, text)| (path, Rc::from(text)))
                        .collect(),
                    chosen: 0,
                    focus,
                    scroll: ScrollHandle::new(),
                });
                cx.notify();
            });
        });
        if let Some(navigation) = self.navigation(id) {
            navigation.finding = Some(task);
        }
    }

    fn step_peek(&mut self, id: Id, by: isize, cx: &mut Context<Self>) {
        let Some(peek) = self.navigation(id).and_then(|n| n.peek.as_mut()) else {
            return;
        };
        let count = peek.places.len().cast_signed();
        if count == 0 {
            return;
        }
        peek.chosen = (peek.chosen.cast_signed() + by)
            .rem_euclid(count)
            .cast_unsigned();
        peek.scroll.scroll_to_item(peek.chosen);
        cx.notify();
    }

    /// Go to the place that is chosen in the list.
    fn open_peeked(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let place = self
            .navigation(id)
            .and_then(|n| n.peek.as_ref())
            .and_then(|peek| peek.places.get(peek.chosen).cloned());
        let Some(place) = place else {
            return;
        };
        self.close_peek(id, window, cx);
        self.view_file_at(
            &place.path,
            Some(place.line),
            Some(place.column),
            window,
            cx,
        );
    }

    fn close_peek(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(navigation) = self.navigation(id) {
            navigation.peek = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Ask how the function that is being called at the cursor is declared, and show that under the editor.
    fn ask_signature(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.file() else {
            return;
        };
        let Content::Text {
            editor, document, ..
        } = &file.content
        else {
            return;
        };
        let (text, cursor) = {
            let editor = editor.read(cx);
            (editor.value().to_string(), editor.cursor())
        };
        let id = file.id;
        let found = document.signature(text, cursor, cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(navigation) = this.navigation(id) {
                    navigation.hint = found;
                    cx.notify();
                }
            });
        });
        if let Some(navigation) = self.navigation(id) {
            navigation.hinting = Some(task);
        }
    }

    /// The cursor moved or the text changed: a `(` or `,` that was typed brings the signature up, and one that is up
    /// follows the cursor.
    pub(in crate::workbench) fn follow_signature(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(file) = self.file() else {
            return;
        };
        let Content::Text { editor, .. } = &file.content else {
            return;
        };
        let editor = editor.read(cx);
        let (text, cursor) = (editor.text().clone(), editor.cursor());
        let typed = text != file.navigation.text;
        let opening = typed
            && cursor > 0
            && matches!(
                editor
                    .value()
                    .get(..cursor)
                    .and_then(|v| v.chars().next_back()),
                Some('(' | ',')
            );
        let shown = file.navigation.hint.is_some();
        if typed && let Some(file) = self.file_mut() {
            file.navigation.text = text;
        }
        if opening || shown {
            self.ask_signature(window, cx);
        }
    }

    /// The keys and entries of the editor that go through the code.
    pub(super) fn navigation_actions(
        view: Stateful<Div>,
        id: Id,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        view.on_action(cx.listener(|this, _: &PeekDefinition, window, cx| {
            this.peek(false, window, cx);
        }))
        .on_action(cx.listener(|this, _: &GoToReferences, window, cx| {
            this.peek(true, window, cx);
        }))
        .on_action(cx.listener(|this, _: &TriggerParameterHints, window, cx| {
            this.ask_signature(window, cx);
        }))
        // On a declaration, there is nowhere to go: what uses it is listed, as in Orca.
        .capture_action(cx.listener(|this, _: &GoToDefinition, window, cx| {
            let declares = this.file().is_some_and(|file| match &file.content {
                Content::Text {
                    editor, document, ..
                } => {
                    let editor = editor.read(cx);
                    document.declares(&editor.value(), editor.cursor())
                }
                _ => false,
            });
            if declares {
                cx.stop_propagation();
                this.peek(true, window, cx);
            }
        }))
        .capture_action(cx.listener(move |this, _: &Escape, _, cx| {
            if let Some(navigation) = this.navigation(id)
                && navigation.hint.take().is_some()
            {
                navigation.hinting = None;
                cx.stop_propagation();
                cx.notify();
            }
        }))
    }

    /// The bar with the signature of the call, the parameter that is being written marked.
    pub(super) fn signature_bar(file: &FileView, cx: &Context<Self>) -> Option<Div> {
        let hint = file.navigation.hint.as_ref()?;
        let active = hint
            .parameters
            .get(hint.active)
            .filter(|range| hint.label.get((*range).clone()).is_some())
            .cloned()
            .unwrap_or(0..0);
        let marked = HighlightStyle {
            color: Some(cx.theme().primary),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let highlights = (!active.is_empty()).then_some((active, marked));
        Some(
            div()
                .debug_selector(|| "signature".to_owned())
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .font_family(cx.theme().mono_font_family.clone())
                .child(StyledText::new(hint.label.clone()).with_highlights(highlights)),
        )
    }

    /// The places of the list, each with its file and its line.
    fn peek_places(&self, id: Id, peek: &Peek, cx: &Context<Self>) -> Stateful<Div> {
        let entries = peek.places.iter().enumerate().map(|(number, place)| {
            let line = peek
                .texts
                .get(&place.path)
                .and_then(|text| text.split('\n').nth(place.line.saturating_sub(1) as usize))
                .unwrap_or_default();
            div()
                .id(("peek-place", number))
                .debug_selector(move || format!("peek-place-{number}"))
                .px_2()
                .cursor_pointer()
                .when(number == peek.chosen, |row| row.bg(cx.theme().list_active))
                .child(div().truncate().child(format!(
                    "{}:{}",
                    self.shown_path(&place.path),
                    place.line
                )))
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(line.trim().to_owned()),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if let Some(peek) = this.navigation(id).and_then(|n| n.peek.as_mut()) {
                        peek.chosen = number;
                        cx.notify();
                    }
                    if event.click_count() == 2 {
                        this.open_peeked(id, window, cx);
                    }
                }))
        });
        div()
            .id("peek-list")
            .w(px(300.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&peek.scroll)
            .children(entries)
    }

    /// The list of places, beside the lines around the one that is chosen.
    pub(super) fn peek_panel(&self, file: &FileView, cx: &Context<Self>) -> Option<Div> {
        let peek = file.navigation.peek.as_ref()?;
        let id = file.id;
        let title = match (peek.places.len(), peek.wanted) {
            (0, Wanted::Definitions) => trf("No definition found for '{}'", &[&peek.name]),
            (0, Wanted::References) => trf("No references found for '{}'", &[&peek.name]),
            (count, Wanted::Definitions) => trf("Definitions ({})", &[&count.to_string()]),
            (count, Wanted::References) => trf("References ({})", &[&count.to_string()]),
        };
        let header = div()
            .flex()
            .justify_between()
            .px_2()
            .child(div().font_weight(FontWeight::BOLD).child(title))
            .child(
                div()
                    .id("peek-close")
                    .px_2()
                    .cursor_pointer()
                    .child("×")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_peek(id, window, cx);
                    })),
            );
        let list = self.peek_places(id, peek, cx);
        let around = lines_around(peek, cx);
        Some(
            div()
                .debug_selector(|| "peek".to_owned())
                .key_context(PEEK)
                .track_focus(&peek.focus)
                .on_action(cx.listener(move |this, _: &PeekNext, _, cx| {
                    this.step_peek(id, 1, cx);
                }))
                .on_action(cx.listener(move |this, _: &PeekPrevious, _, cx| {
                    this.step_peek(id, -1, cx);
                }))
                .on_action(cx.listener(move |this, _: &PeekOpen, window, cx| {
                    this.open_peeked(id, window, cx);
                }))
                .on_action(cx.listener(move |this, _: &PeekClose, window, cx| {
                    this.close_peek(id, window, cx);
                }))
                .v_flex()
                .flex_none()
                .h(px(260.))
                .border_1()
                .border_color(cx.theme().primary)
                .rounded_md()
                .child(header)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .gap_2()
                        .children(around)
                        .children((!peek.places.is_empty()).then_some(list)),
                ),
        )
    }
}

/// The lines around the place that is chosen, its own line marked.
fn lines_around(peek: &Peek, cx: &App) -> Option<Div> {
    let place = peek.places.get(peek.chosen)?;
    let at = place.line.saturating_sub(1) as usize;
    let lines = peek
        .texts
        .get(&place.path)
        .into_iter()
        .flat_map(|text| text.split('\n').enumerate())
        .skip(at.saturating_sub(BEFORE))
        .take(BEFORE + 1 + AFTER)
        .map(|(number, line)| {
            div()
                .flex()
                .gap_2()
                .whitespace_nowrap()
                .when(number == at, |row| row.bg(cx.theme().selection))
                .child(
                    div()
                        .w_10()
                        .flex_none()
                        .text_color(cx.theme().muted_foreground)
                        .child((number + 1).to_string()),
                )
                .child(line.to_owned())
        });
    Some(
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .font_family(cx.theme().mono_font_family.clone())
            .children(lines),
    )
}
