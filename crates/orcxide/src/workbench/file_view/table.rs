// The editable table of comma separated values is ported from Orca (https://github.com/stablyai/orca), commit
// ac959917b:
//   src/renderer/src/components/editor/csv/CsvViewer.tsx
//   src/renderer/src/components/editor/csv/csv-delimiter-picker.tsx
//   src/renderer/src/components/editor/csv/editing/CsvTableToolbar.tsx
//   src/renderer/src/components/editor/csv/editing/csv-grid-keyboard.ts
//   src/renderer/src/components/editor/csv/editing/useCsvTableEditor.ts
//   src/renderer/src/components/editor/csv/editing/useCsvEditHistory.ts
//   src/renderer/src/components/editor/csv/editing/clipboard/useCsvClipboard.ts
//   src/renderer/src/components/editor/csv/grid/CsvGrid.tsx
//   src/renderer/src/components/editor/csv/grid/CsvGridCell.tsx
//   src/renderer/src/components/editor/csv/grid/CsvCellValue.tsx
//   src/renderer/src/components/editor/csv/grid/columns/CsvColumnResizeHandle.tsx
//   src/renderer/src/components/editor/csv/preview/CsvPagedViewer.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The table of a CSV or TSV file. The text of the editor of the file is what is changed, so that saving, the mark of
//! unsaved changes and drafts are those of any file.

mod model;

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Escape, IndentInline, Input, InputEvent, InputState, Rope, Textarea, TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Content, FileView, Look, Preview};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use model::{
    CellEdit, Document, History, Mutation, Position, Problem, Selection, Sort, Span, source_row,
};

const ROW_HEIGHT: f32 = 28.0;
const NARROWEST: f32 = 48.0;
const WIDEST: f32 = 1200.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Delimiter {
    #[default]
    Auto,
    Comma,
    Semicolon,
    Tab,
}

fn delimiter_name(delimiter: char) -> &'static str {
    tr(match delimiter {
        ',' => "Comma",
        ';' => "Semicolon",
        _ => "Tab",
    })
}

/// What the text was read as.
enum Parsed {
    Unread,
    Edit(Rc<Document>),
    /// A large file: the places of its records, which are read as they are shown.
    Read {
        text: SharedString,
        spans: Rc<Vec<Span>>,
    },
    Problem(Problem),
}

/// A cell whose text is being typed.
struct Editing {
    position: Position,
    row: usize,
    /// The file as it was before the typing.
    before: Rc<Document>,
    input: Entity<TextareaState>,
    /// What is typed is not in the file.
    failed: bool,
    _typed: Subscription,
}

/// What is noted with a step that can be taken back.
#[derive(Clone, Default)]
struct Noted {
    /// Rows are those of the file: a sort or filter can change before the step is undone.
    selection: Option<Selection>,
    widths: Option<(BTreeMap<usize, u16>, BTreeMap<usize, u16>)>,
}

pub(super) struct Table {
    delimiter: Delimiter,
    detected: char,
    sort: Option<Sort>,
    filter: Entity<InputState>,
    query: String,
    parsed: Parsed,
    columns: usize,
    /// The text that was read.
    text: Rope,
    shown: Option<Rc<Vec<usize>>>,
    selection: Option<Selection>,
    editing: Option<Editing>,
    history: History<Noted>,
    widths: BTreeMap<usize, u16>,
    fitted: Vec<f32>,
    problem: Option<Problem>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    sideways: ScrollHandle,
    dragging: bool,
    resizing: Option<(usize, Pixels, f32)>,
    _watch: Subscription,
}

impl Table {
    /// Take what was chosen in the table of the same file before it was read again, and what can be undone.
    pub(super) fn keep_choices(&mut self, kept: Self) {
        self.delimiter = kept.delimiter;
        self.sort = kept.sort;
        self.query = kept.query;
        self.filter = kept.filter;
        self.history = kept.history;
        self.parsed = Parsed::Unread;
    }

    /// Whether it has the focus.
    pub(super) const fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// Whether it holds something typed that the file does not.
    pub(super) fn holds_unwritten(&self) -> bool {
        self.editing.as_ref().is_some_and(|editing| editing.failed)
    }

    const fn delimiter(&self) -> char {
        match self.delimiter {
            Delimiter::Auto => self.detected,
            Delimiter::Comma => ',',
            Delimiter::Semicolon => ';',
            Delimiter::Tab => '\t',
        }
    }

    const fn document(&self) -> Option<&Rc<Document>> {
        match &self.parsed {
            Parsed::Edit(document) => Some(document),
            _ => None,
        }
    }

    fn records(&self) -> usize {
        match &self.parsed {
            Parsed::Edit(document) => document.rows.len(),
            Parsed::Read { spans, .. } => spans.len(),
            Parsed::Unread | Parsed::Problem(_) => 0,
        }
    }

    /// How many rows are under the heading.
    fn rows(&self) -> usize {
        self.shown
            .as_ref()
            .map_or_else(|| self.records().saturating_sub(1), |shown| shown.len())
    }

    /// The fields of the row of the view; 0 is the heading.
    fn row(&self, at: usize) -> Vec<String> {
        let shown = self.shown.as_ref().map(|shown| shown.as_slice());
        let Some(row) = source_row(at, shown) else {
            return Vec::new();
        };
        match &self.parsed {
            Parsed::Edit(document) => document.rows.get(row).cloned().unwrap_or_default(),
            Parsed::Read { text, spans } => spans
                .get(row)
                .map_or_default(|&span| model::record(text, self.delimiter(), span)),
            Parsed::Unread | Parsed::Problem(_) => Vec::new(),
        }
    }

    fn inspect(&mut self) {
        let sort = self.sort.filter(|sort| sort.column < self.columns);
        self.shown = self.document().and_then(|document| {
            model::inspected(&document.rows, &self.query, sort, document.delimiter).map(Rc::new)
        });
    }

    /// Read `text` again.
    fn read(&mut self, path: &str, text: &str) {
        let large = text.len() >= model::READ_ONLY_FROM;
        self.detected = model::detect_delimiter(path, text, false);
        let delimiter = self.delimiter();
        self.parsed = if large {
            match model::index(text, delimiter) {
                Ok((spans, columns)) => {
                    self.columns = columns;
                    Parsed::Read {
                        text: text.to_owned().into(),
                        spans: Rc::new(spans),
                    }
                }
                Err(problem) => Parsed::Problem(problem),
            }
        } else {
            match Document::parse(text.to_owned(), delimiter) {
                Ok(document) => {
                    self.columns = document.columns;
                    Parsed::Edit(Rc::new(document))
                }
                Err(problem) => Parsed::Problem(problem),
            }
        };
        if matches!(self.parsed, Parsed::Problem(_)) {
            self.columns = 0;
        }
        if large {
            self.query.clear();
            self.sort = None;
        }
        self.inspect();
        self.fit();
    }

    /// The widths that the heading and the first rows ask for.
    fn fit(&mut self) {
        let mut fitted = vec![80.0_f32; self.columns];
        let sample = self.records().min(201);
        let shown = self.shown.take();
        for row in 0..sample {
            for (width, cell) in fitted.iter_mut().zip(self.row(row)) {
                let long = u16::try_from(cell.chars().take(60).count()).unwrap_or(60);
                *width = width.max(f32::from(long).mul_add(7.0, 24.0).min(320.0));
            }
        }
        self.shown = shown;
        self.fitted = fitted;
    }

    fn width(&self, column: usize) -> f32 {
        self.widths.get(&column).map_or_else(
            || self.fitted.get(column).copied().unwrap_or(80.0),
            |&width| f32::from(width),
        )
    }

    /// Keep the selection inside the table.
    fn clamp(&mut self) {
        let (rows, columns) = (self.rows(), self.columns);
        let inside = |at: Position| Position {
            row: at.row.min(rows),
            column: at.column.min(columns.saturating_sub(1)),
        };
        self.selection = self
            .selection
            .filter(|_| columns > 0)
            .map(|selection| Selection {
                anchor: inside(selection.anchor),
                focus: inside(selection.focus),
            });
    }
}

/// Read the text into the table of a tab that shows it, and say whether it had to be.
fn read_table(
    file: &mut FileView,
    widths: &BTreeMap<String, BTreeMap<usize, u16>>,
    cx: &App,
) -> bool {
    let (Content::Text { editor, .. }, Some(table)) = (&file.content, &mut file.table) else {
        return false;
    };
    if file.look != Look::Preview {
        return false;
    }
    let rope = editor.read(cx).text();
    if !matches!(table.parsed, Parsed::Unread) && *rope == table.text {
        return false;
    }
    table.text = rope.clone();
    let text = editor.read(cx).value();
    table.read(&file.path.to_string_lossy(), &text);
    // What was changed elsewhere can put another record at the same place.
    table.selection = None;
    table.editing = None;
    table.problem = None;
    table.widths = widths
        .get(&widths_key(&file.path, table.delimiter()))
        .cloned()
        .unwrap_or_default();
    true
}

/// The key under which the widths of the columns of a file are kept.
fn widths_key(path: &std::path::Path, delimiter: char) -> String {
    format!("{}\u{1f}{delimiter}", path.display())
}

impl Workbench {
    /// Give a CSV or TSV file its table, watching the editor of the file.
    pub(super) fn make_table(
        &self,
        file: &mut FileView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Content::Text { editor, .. }, Some(Preview::Table(_))) =
            (&file.content, Preview::of(&file.path))
        else {
            file.table = None;
            return;
        };
        let watch = cx.observe(editor, |this, editor, cx| {
            let id = this
                .files
                .iter()
                .find(|file| matches!(&file.content, Content::Text { editor: held, .. } if *held == editor))
                .map(|file| file.id);
            if let Some(id) = id {
                this.sync_table(id, cx);
            }
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter rows")));
        cx.subscribe(&filter, |this, input, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let id = this
                .files
                .iter()
                .find(|file| {
                    file.table
                        .as_ref()
                        .is_some_and(|table| table.filter == input)
                })
                .map(|file| file.id);
            if let Some(id) = id {
                let query = input.read(cx).value().to_string();
                this.filter_table(id, query, cx);
            }
        })
        .detach();
        file.table = Some(Box::new(Table {
            delimiter: Delimiter::default(),
            detected: ',',
            sort: None,
            filter,
            query: String::new(),
            parsed: Parsed::Unread,
            columns: 0,
            text: Rope::from(""),
            shown: None,
            selection: None,
            editing: None,
            history: History::default(),
            widths: BTreeMap::new(),
            fitted: Vec::new(),
            problem: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            sideways: ScrollHandle::new(),
            dragging: false,
            resizing: None,
            _watch: watch,
        }));
        read_table(file, &self.kept.view.table_widths, cx);
    }

    /// Read the text of the editor again where the table of the tab does not show it.
    pub(super) fn sync_table(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        if read_table(file, &self.kept.view.table_widths, cx) {
            cx.notify();
        }
    }

    fn table_of(&mut self, id: Id) -> Option<&mut Table> {
        self.files
            .iter_mut()
            .find(|file| file.id == id)?
            .table
            .as_deref_mut()
    }

    /// Put `source` in the editor of the file, and show it.
    fn write_table(&mut self, id: Id, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let (Content::Text { editor, .. }, Some(table)) = (&file.content, &mut file.table) else {
            return;
        };
        let old = editor.read(cx).value();
        if *old == *source {
            return;
        }
        // A file that was changed is more than looked at.
        file.preview = false;
        let delimiter = table.delimiter();
        match Document::parse(source.to_owned(), delimiter) {
            Ok(document) => {
                table.columns = document.columns;
                table.parsed = Parsed::Edit(Rc::new(document));
            }
            Err(problem) => table.parsed = Parsed::Problem(problem),
        }
        table.text = Rope::from(source);
        table.inspect();
        table.fitted.resize(table.columns, 80.0);
        let (range, new) = super::editing::difference(&old, source);
        let editor = editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(new.to_owned(), window, cx);
        });
        cx.notify();
    }

    fn keep_table_widths(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        let Some(table) = &file.table else {
            return;
        };
        let key = widths_key(&file.path, table.delimiter());
        let widths = table.widths.clone();
        self.arrange_window(
            |view| {
                if widths.is_empty() {
                    view.table_widths.remove(&key);
                } else {
                    view.table_widths.insert(key, widths);
                }
            },
            cx,
        );
    }

    /// Take the typed cell as it is. `false` when what is typed is not in the file, and the cell stays open.
    pub(super) fn commit_cell(&mut self, id: Id, cx: &mut Context<Self>) -> bool {
        let Some(table) = self.table_of(id) else {
            return true;
        };
        let Some(editing) = &table.editing else {
            return true;
        };
        if editing.failed {
            return false;
        }
        let before = editing.before.clone();
        let selection = table.selection;
        if let (Some(editing), Some(after)) = (table.editing.take(), table.document()) {
            let at = Position {
                row: editing.row,
                column: editing.position.column,
            };
            let noted = Noted {
                selection: selection.map(|_| Selection::moved(None, at, false)),
                widths: None,
            };
            let after = after.source.clone();
            table.history.record(&before.source, &after, noted);
        }
        cx.notify();
        true
    }

    fn select_cell(
        &mut self,
        id: Id,
        to: Position,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.commit_cell(id, cx) {
            return false;
        }
        let Some(table) = self.table_of(id) else {
            return false;
        };
        table.selection = Some(Selection::moved(table.selection, to, extend));
        if to.row > 0 {
            table
                .scroll
                .scroll_to_item(to.row - 1, ScrollStrategy::Nearest);
        }
        let left: f32 = (0..to.column).map(|column| table.width(column)).sum();
        let seen = f32::from(table.sideways.bounds().size.width) - number_width(table.rows());
        let mut offset = table.sideways.offset();
        let from = -f32::from(offset.x);
        if left < from {
            offset.x = px(-left);
        } else if seen > 0.0 && left + table.width(to.column) > from + seen {
            offset.x = px(-(left + table.width(to.column) - seen));
        }
        table.sideways.set_offset(offset);
        table.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Open the cell for typing.
    pub(super) fn edit_table_cell(
        &mut self,
        id: Id,
        position: Position,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_cell(id, cx) {
            return;
        }
        let Some(table) = self.table_of(id) else {
            return;
        };
        let Some(document) = table.document().cloned() else {
            return;
        };
        let shown = table.shown.as_ref().map(|shown| shown.as_slice());
        let Some((row, record)) =
            source_row(position.row, shown).and_then(|row| Some((row, document.rows.get(row)?)))
        else {
            return;
        };
        let value = record.get(position.column).cloned().unwrap_or_default();
        // Typing a separator must not change which one is read.
        if table.delimiter == Delimiter::Auto {
            table.delimiter = match table.detected {
                ',' => Delimiter::Comma,
                ';' => Delimiter::Semicolon,
                _ => Delimiter::Tab,
            };
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 1)
                .submit_on_enter(true)
                .default_value(value)
        });
        let typed =
            cx.subscribe_in(
                &input,
                window,
                move |this, input, event, window, cx| match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value().to_string();
                        this.type_table_cell(id, value, window, cx);
                    }
                    InputEvent::PressEnter { shift: false, .. } | InputEvent::Blur => {
                        let held = this
                            .table_of(id)
                            .and_then(|table| table.editing.as_ref())
                            .is_some_and(|editing| editing.input == *input);
                        if held && this.commit_cell(id, cx) && !matches!(event, InputEvent::Blur) {
                            this.focus_table(id, window, cx);
                        }
                    }
                    _ => {}
                },
            );
        let Some(table) = self.table_of(id) else {
            return;
        };
        table.selection = Some(Selection::moved(None, position, false));
        table.editing = Some(Editing {
            position,
            row,
            before: document,
            input: input.clone(),
            failed: false,
            _typed: typed,
        });
        input.update(cx, |input, cx| {
            // What is typed goes after what is there, as in a text field of a page.
            let end = input.value().len();
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn type_table_cell(
        &mut self,
        id: Id,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.table_of(id) else {
            return;
        };
        let Some(editing) = &mut table.editing else {
            return;
        };
        let written = editing.before.mutated(&Mutation::Cells(vec![CellEdit {
            row: editing.row,
            column: editing.position.column,
            value,
        }]));
        match written {
            Ok(source) => {
                editing.failed = false;
                table.problem = None;
                // The rows stay where they are while one is typed in.
                let shown = table.shown.clone();
                self.write_table(id, &source, window, cx);
                if let Some(table) = self.table_of(id) {
                    table.shown = shown;
                }
            }
            Err(problem) => {
                editing.failed = true;
                table.problem = Some(problem);
            }
        }
        cx.notify();
    }

    /// Put the cell back as it was before it was typed in.
    fn cancel_cell(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.table_of(id).and_then(|table| table.editing.take()) else {
            return;
        };
        if let Some(table) = self.table_of(id) {
            table.problem = None;
        }
        self.write_table(id, &editing.before.source, window, cx);
        self.focus_table(id, window, cx);
    }

    fn focus_table(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(table) = self.table_of(id) {
            table.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Change the table, and note the step.
    fn change_table(
        &mut self,
        id: Id,
        mutation: &Mutation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_cell(id, cx) {
            return;
        }
        let Some(table) = self.table_of(id) else {
            return;
        };
        let Some(document) = table.document().cloned() else {
            return;
        };
        let source = match document.mutated(mutation) {
            Ok(source) => source,
            Err(problem) => {
                table.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        table.problem = None;
        if source == document.source {
            return;
        }
        if table.delimiter == Delimiter::Auto {
            table.delimiter = match table.detected {
                ',' => Delimiter::Comma,
                ';' => Delimiter::Semicolon,
                _ => Delimiter::Tab,
            };
        }
        let before_widths = table.widths.clone();
        let chosen: BTreeMap<usize, f32> = before_widths
            .iter()
            .map(|(&column, &width)| (column, f32::from(width)))
            .collect();
        let remapped = model::remapped_widths(&chosen, document.columns, mutation);
        if remapped != chosen {
            table.widths = before_widths
                .iter()
                .filter_map(|(&column, &width)| {
                    let to = model::remapped_widths(
                        &BTreeMap::from([(column, f32::from(width))]),
                        document.columns,
                        mutation,
                    );
                    to.keys().next().map(|&to| (to, width))
                })
                .collect();
        }
        let shown = table.shown.as_ref().map(|shown| shown.as_slice());
        let noted = Noted {
            selection: table.selection.and_then(|selection| {
                let at = Position {
                    row: source_row(selection.focus.row, shown)?,
                    column: selection.focus.column,
                };
                Some(Selection::moved(None, at, false))
            }),
            widths: (table.widths != before_widths).then(|| (before_widths, table.widths.clone())),
        };
        table.history.record(&document.source, &source, noted);
        match mutation {
            Mutation::MoveColumn { from, to } => {
                table.selection = table
                    .selection
                    .and_then(|selection| selection.after_column_move(*from, *to));
                table.sort = None;
            }
            Mutation::DeleteColumns(_) | Mutation::InsertColumn { .. } => {
                table.selection = None;
                table.sort = None;
            }
            Mutation::DeleteRows(_) | Mutation::InsertRows { .. } => table.selection = None,
            Mutation::Cells(_) => {}
        }
        self.write_table(id, &source, window, cx);
        if let Some(table) = self.table_of(id) {
            table.clamp();
            table.fit();
        }
        self.keep_table_widths(id, cx);
    }

    fn travel_table(&mut self, id: Id, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table_of(id) else {
            return;
        };
        if table.editing.is_some() {
            return;
        }
        let Some(source) = table.document().map(|document| document.source.clone()) else {
            return;
        };
        let Some((source, noted)) = table.history.travel(&source, undo) else {
            return;
        };
        if let Some((before, after)) = noted.widths {
            table.widths = if undo { before } else { after };
            table.sort = None;
        }
        self.write_table(id, &source, window, cx);
        if let Some(table) = self.table_of(id) {
            // The record of the file at the row of the view that now shows it.
            table.selection = noted.selection.and_then(|selection| {
                let row = match &table.shown {
                    Some(shown) if selection.focus.row > 0 => {
                        shown.iter().position(|&row| row == selection.focus.row)? + 1
                    }
                    _ => selection.focus.row,
                };
                Some(Selection::moved(
                    None,
                    Position {
                        row,
                        ..selection.focus
                    },
                    false,
                ))
            });
            table.clamp();
            table.fit();
        }
        self.keep_table_widths(id, cx);
    }

    /// Ask before `what` is lost, then do `run`.
    fn ask_table_loss(
        &mut self,
        title: String,
        lines: Vec<Line>,
        label: &'static str,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let choice = Choice::new("confirm-table-loss", label, true, run);
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Make `mutation` after it was agreed to what it loses; nothing is asked when nothing is lost.
    #[allow(clippy::too_many_lines)]
    fn lose_from_table(
        &mut self,
        id: Id,
        mutation: Mutation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.commit_cell(id, cx) {
            return;
        }
        let Some(document) = self
            .table_of(id)
            .and_then(|table| table.document().cloned())
        else {
            return;
        };
        let held = |row: usize, column: usize| {
            document
                .rows
                .get(row)
                .and_then(|row| row.get(column))
                .map_or("", String::as_str)
        };
        let named = |row: &[String]| {
            let text = row.join(", ").replace(['\r', '\n'], " ");
            if text.chars().count() > 60 {
                format!("{}…", text.chars().take(60).collect::<String>())
            } else {
                text
            }
        };
        let (title, lines, label) = match &mutation {
            Mutation::DeleteRows(rows) => {
                let lost: Vec<String> = rows
                    .iter()
                    .filter_map(|&row| Some(format!("{}: {}", row, named(document.rows.get(row)?))))
                    .collect();
                if lost.is_empty() {
                    return;
                }
                (
                    tr("Delete selected rows?").to_owned(),
                    crate::workbench::confirm::listed("Rows that are deleted: {}", &lost),
                    "Delete",
                )
            }
            Mutation::DeleteColumns(columns) => {
                let lost: Vec<String> = columns
                    .iter()
                    .map(|&column| {
                        let heading = held(0, column);
                        if heading.is_empty() {
                            trf("Column {}", &[&(column + 1).to_string()])
                        } else {
                            named(&[heading.to_owned()])
                        }
                    })
                    .collect();
                let mut lines =
                    crate::workbench::confirm::listed("Columns that are deleted: {}", &lost);
                lines.push(Line::Text(trf(
                    "Their values in all {} rows are lost.",
                    &[&document.rows.len().saturating_sub(1).to_string()],
                )));
                (tr("Delete selected columns?").to_owned(), lines, "Delete")
            }
            Mutation::Cells(edits) => {
                let lost: Vec<String> = edits
                    .iter()
                    .filter(|edit| {
                        let old = held(edit.row, edit.column);
                        !old.is_empty() && old != edit.value
                    })
                    .map(|edit| named(&[held(edit.row, edit.column).to_owned()]))
                    .collect();
                if lost.is_empty() {
                    return self.change_table(id, &mutation, window, cx);
                }
                // A paste that does not fit says so before anything is asked.
                if let Err(problem) = document.mutated(&mutation) {
                    if let Some(table) = self.table_of(id) {
                        table.problem = Some(problem);
                        cx.notify();
                    }
                    return;
                }
                let clearing = edits.iter().all(|edit| edit.value.is_empty());
                (
                    tr(if clearing {
                        "Clear selected cells?"
                    } else {
                        "Paste over selected cells?"
                    })
                    .to_owned(),
                    crate::workbench::confirm::listed("Values that are replaced: {}", &lost),
                    if clearing { "Clear" } else { "Paste" },
                )
            }
            _ => return self.change_table(id, &mutation, window, cx),
        };
        let before = document.source.clone();
        self.ask_table_loss(
            title,
            lines,
            label,
            move |this, window, cx| {
                // Only of the file that was asked about.
                let same = this
                    .table_of(id)
                    .and_then(|table| table.document())
                    .is_some_and(|document| document.source == before);
                if same {
                    this.change_table(id, &mutation, window, cx);
                    this.focus_table(id, window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// The rows of the file that the selection shows, without the heading.
    fn selected_rows(table: &Table) -> Vec<usize> {
        let shown = table.shown.as_ref().map(|shown| shown.as_slice());
        table.selection.map_or_default(|selection| {
            selection
                .rows()
                .filter_map(|row| source_row(row, shown))
                .filter(|&row| row > 0)
                .collect()
        })
    }

    fn delete_table_rows(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.table_of(id).map_or_default(|t| Self::selected_rows(t));
        if !rows.is_empty() {
            self.lose_from_table(id, Mutation::DeleteRows(rows), window, cx);
        }
    }

    fn delete_table_columns(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let columns = self
            .table_of(id)
            .and_then(|table| table.selection)
            .map_or_default(|selection| selection.columns().collect::<Vec<_>>());
        if !columns.is_empty() {
            self.lose_from_table(id, Mutation::DeleteColumns(columns), window, cx);
        }
    }

    fn copy_cells(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(table) = self.table_of(id) else {
            return;
        };
        let (Some(selection), Some(document)) = (table.selection, table.document()) else {
            return;
        };
        let shown = table.shown.as_ref().map(|shown| shown.as_slice());
        match model::copied(&selection, &document.rows, shown) {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(problem) => {
                table.problem = Some(problem);
                cx.notify();
            }
        }
    }

    /// Paste `text` over the selection, or clear it with an empty one.
    fn paste_cells(&mut self, id: Id, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table_of(id) else {
            return;
        };
        let (Some(selection), Some(document)) = (table.selection, table.document()) else {
            return;
        };
        let shown = table.shown.as_ref().map(|shown| shown.as_slice());
        match model::pasted(text, &selection, document.rows.len(), table.columns, shown) {
            Ok(edits) => self.lose_from_table(id, Mutation::Cells(edits), window, cx),
            Err(problem) => {
                table.problem = Some(problem);
                cx.notify();
            }
        }
    }

    fn paste_clipboard(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        // A picture or files on the clipboard do not clear cells.
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_cells(id, &text, window, cx);
        }
    }

    pub(super) fn table_key(
        &mut self,
        id: Id,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.table_of(id) else {
            return;
        };
        if !table.focus.is_focused(window) {
            return;
        }
        let held = stroke.modifiers;
        let (rows, columns) = (table.rows(), table.columns);
        let selection = table.selection;
        let editable = table.document().is_some();
        if held.control && !held.alt && !held.platform {
            match (stroke.key.as_str(), held.shift) {
                ("c", false) if editable => self.copy_cells(id, cx),
                ("v", false) if editable => self.paste_clipboard(id, window, cx),
                ("a", false) if editable && columns > 0 => {
                    table.selection = Some(Selection {
                        anchor: Position { row: 0, column: 0 },
                        focus: Position {
                            row: rows,
                            column: columns - 1,
                        },
                    });
                }
                ("z", false) => self.travel_table(id, true, window, cx),
                ("z", true) | ("y", false) => self.travel_table(id, false, window, cx),
                ("home" | "end", _) => {}
                _ => return,
            }
            if !matches!(stroke.key.as_str(), "home" | "end") {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        } else if held.alt || held.platform {
            return;
        }
        if !editable || columns == 0 {
            return;
        }
        let active = selection.map_or(Position { row: 0, column: 0 }, |s| s.focus);
        let mut to = active;
        match stroke.key.as_str() {
            "enter" | "f2" => {
                self.edit_table_cell(id, active, window, cx);
                cx.stop_propagation();
                return;
            }
            "delete" | "backspace" => {
                if selection.is_some() {
                    self.paste_cells(id, "", window, cx);
                }
                cx.stop_propagation();
                return;
            }
            "escape" => {
                if let Some(table) = self.table_of(id) {
                    table.selection = None;
                }
                cx.notify();
                return;
            }
            "up" => to.row = to.row.saturating_sub(1),
            "down" => to.row = (to.row + 1).min(rows),
            "left" => to.column = to.column.saturating_sub(1),
            "right" => to.column = (to.column + 1).min(columns - 1),
            "home" => {
                to.column = 0;
                if held.control {
                    to.row = 0;
                }
            }
            "end" => {
                to.column = columns - 1;
                if held.control {
                    to.row = rows;
                }
            }
            "tab" => {
                if held.shift {
                    if to.column > 0 {
                        to.column -= 1;
                    } else if to.row > 0 {
                        (to.row, to.column) = (to.row - 1, columns - 1);
                    } else {
                        return;
                    }
                } else if to.column + 1 < columns {
                    to.column += 1;
                } else if to.row < rows {
                    (to.row, to.column) = (to.row + 1, 0);
                } else {
                    return;
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        self.select_cell(id, to, held.shift && stroke.key != "tab", window, cx);
    }

    pub(super) fn table_view(file: &FileView, cx: &Context<Self>) -> AnyElement {
        let id = file.id;
        let Some(table) = &file.table else {
            return div().into_any_element();
        };
        if let Parsed::Problem(problem) = table.parsed {
            return div()
                .id(("file-body", id))
                .size_full()
                .child(tr(problem.message()))
                .child(Self::table_footer(id, table, cx))
                .into_any_element();
        }
        let editable = table.document().is_some();
        let theme = cx.theme();
        let body = if table.records() == 0 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted_foreground)
                .child(tr("Empty file"))
                .into_any_element()
        } else {
            Self::table_grid(id, table, cx)
        };
        div()
            .id(("file-body", id))
            .debug_selector(|| "table".to_owned())
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let Some(table) = this.table_of(id) else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                if let Some((column, from, width)) = table.resizing {
                    let width =
                        (width + f32::from(event.position.x - from)).clamp(NARROWEST, WIDEST);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    table.widths.insert(column, width as u16);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    let Some(table) = this.table_of(id) else {
                        return;
                    };
                    table.dragging = false;
                    if table.resizing.take().is_some() {
                        this.keep_table_widths(id, cx);
                    }
                }),
            )
            .child(if editable {
                Self::table_toolbar(id, table, cx).into_any_element()
            } else {
                div()
                    .debug_selector(|| "table-read-only".to_owned())
                    .text_color(theme.muted_foreground)
                    .child(tr("Large file preview · Read-only"))
                    .into_any_element()
            })
            .children(table.problem.map(|problem| {
                div()
                    .debug_selector(|| "table-problem".to_owned())
                    .text_color(theme.danger)
                    .child(tr(problem.message()))
            }))
            .child(body)
            .child(Self::table_footer(id, table, cx))
            .into_any_element()
    }

    fn table_grid(id: Id, table: &Table, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let total: f32 =
            number_width(table.rows()) + (0..table.columns).map(|c| table.width(c)).sum::<f32>();
        let rows = uniform_list(
            ("table-rows", id),
            table.rows(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let Some(table) = this
                    .files
                    .iter()
                    .find(|file| file.id == id)
                    .and_then(|file| file.table.as_ref())
                else {
                    return Vec::new();
                };
                range
                    .map(|at| Self::table_line(id, table, at + 1, cx))
                    .collect()
            }),
        )
        .track_scroll(&table.scroll)
        .flex_1()
        .w(px(total));
        div()
            .id(("table-grid", id))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_x_scroll()
            .track_scroll(&table.sideways)
            .track_focus(&table.focus)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.table_key(id, &event.keystroke, window, cx);
            }))
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .child(
                div()
                    .h_full()
                    .w(px(total))
                    .flex()
                    .flex_col()
                    .child(Self::table_line(id, table, 0, cx))
                    .child(rows),
            )
            .into_any_element()
    }

    /// The row at `at` of the view; 0 is the heading.
    fn table_line(id: Id, table: &Table, at: usize, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let number = number_width(table.rows());
        let values = table.row(at);
        let header = at == 0;
        // Only the columns in view are laid out: a table can have thousands.
        let from = -f32::from(table.sideways.offset().x);
        let seen = f32::from(table.sideways.bounds().size.width);
        let seen = if seen > 0.0 { seen } else { 4000.0 };
        let mut left = number;
        let mut cells = Vec::new();
        for column in 0..table.columns {
            let width = table.width(column);
            if left + width >= from && left <= from + seen + 200.0 {
                let value = values.get(column).map_or("", String::as_str);
                cells.push(Self::table_cell(id, table, (at, column), value, left, cx));
            }
            left += width;
        }
        div()
            .relative()
            .h(px(ROW_HEIGHT))
            .w(px(left))
            .when(header, |row| {
                row.bg(theme.muted).font_weight(FontWeight::MEDIUM)
            })
            .children(cells)
            // Over the cells, so that it stays while they go by to the side.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(from.max(0.0)))
                    .w(px(number))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px_2()
                    .border_b_1()
                    .border_r_1()
                    .border_color(theme.border)
                    .bg(if header {
                        theme.muted
                    } else {
                        theme.background
                    })
                    .text_color(theme.muted_foreground)
                    .child(if header {
                        "#".to_owned()
                    } else {
                        at.to_string()
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_lines)]
    fn table_cell(
        id: Id,
        table: &Table,
        (row, column): (usize, usize),
        value: &str,
        left: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let position = Position { row, column };
        let selected = table
            .selection
            .is_some_and(|selection| selection.holds(row, column));
        let focused = table
            .selection
            .is_some_and(|selection| selection.focus == position);
        let typed = table
            .editing
            .as_ref()
            .filter(|editing| editing.position == position);
        let url = value.trim();
        let url = (row > 0 && is_web_address(url)).then(|| url.to_owned());
        let cell = div()
            .id(SharedString::from(format!("cell-{id}-{row}-{column}")))
            .debug_selector(move || format!("cell-{row}-{column}"))
            .absolute()
            .top_0()
            .left(px(left))
            .w(px(table.width(column)))
            .h_full()
            .flex()
            .items_center()
            .border_b_1()
            .border_r_1()
            .border_color(if focused { theme.ring } else { theme.border })
            .when(selected, |cell| cell.bg(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let editing = this.table_of(id).is_some_and(|table| {
                        table
                            .editing
                            .as_ref()
                            .is_some_and(|editing| editing.position == position)
                    });
                    if editing {
                        return;
                    }
                    cx.stop_propagation();
                    window.prevent_default();
                    if event.click_count == 2 {
                        this.edit_table_cell(id, position, window, cx);
                    } else if this.select_cell(id, position, event.modifiers.shift, window, cx)
                        && let Some(table) = this.table_of(id)
                    {
                        table.dragging = true;
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    let dragged = event.pressed_button == Some(MouseButton::Left)
                        && this.table_of(id).is_some_and(|table| {
                            table.dragging && table.selection.is_some_and(|s| s.focus != position)
                        });
                    if dragged {
                        this.select_cell(id, position, true, window, cx);
                    }
                }),
            );
        let cell = if let Some(editing) = typed {
            cell.child(
                div()
                    .size_full()
                    .capture_action(cx.listener(move |this, _: &Escape, window, cx| {
                        cx.stop_propagation();
                        this.cancel_cell(id, window, cx);
                    }))
                    .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                        cx.stop_propagation();
                        if this.commit_cell(id, cx) {
                            this.focus_table(id, window, cx);
                        }
                    }))
                    .child(Textarea::new(&editing.input).xsmall()),
            )
        } else if let Some(url) = url {
            cell.child(
                div()
                    .id(SharedString::from(format!("link-{id}-{row}-{column}")))
                    .mx_2()
                    .truncate()
                    .underline()
                    .cursor_pointer()
                    .text_color(theme.link)
                    .child(value.to_owned())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let shift = event.modifiers().shift;
                        this.open_terminal_link(url.clone(), shift, window, cx);
                    })),
            )
        } else {
            cell.child(
                div()
                    .px_2()
                    .truncate()
                    .child(value.replace(['\r', '\n'], " ")),
            )
        };
        let cell = cell.when(row == 0, |cell| {
            let width = table.width(column);
            cell.child(
                div()
                    .debug_selector(move || format!("resize-{column}"))
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(8.0))
                    .h_full()
                    .cursor_col_resize()
                    .hover(|handle| handle.bg(theme.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            let Some(table) = this.table_of(id) else {
                                return;
                            };
                            if event.click_count == 2 {
                                table.widths.remove(&column);
                                this.keep_table_widths(id, cx);
                                cx.notify();
                            } else {
                                table.resizing = Some((column, event.position.x, width));
                            }
                        }),
                    ),
            )
        });
        cell.into_any_element()
    }

    fn table_toolbar(id: Id, table: &Table, cx: &Context<Self>) -> Div {
        let selected = table.selection.is_some();
        let button = |name: &'static str, label: &'static str| {
            Button::new((name, id))
                .debug_selector(move || name.to_owned())
                .label(tr(label))
                .ghost()
                .xsmall()
        };
        let this = cx.weak_entity();
        let menu =
            |name: &'static str,
             label: &'static str,
             build: fn(PopupMenu, Id, &WeakEntity<Self>, &App) -> PopupMenu| {
                let this = this.clone();
                button(name, label).dropdown_menu(move |menu, _, cx| build(menu, id, &this, cx))
            };
        let sorted = table.sort.and_then(|sort| {
            let heading = table.row(0).get(sort.column).cloned();
            let heading = heading
                .filter(|heading| !heading.is_empty())
                .unwrap_or_else(|| trf("Column {}", &[&(sort.column + 1).to_string()]));
            (sort.column < table.columns).then(|| {
                let said = if sort.ascending {
                    trf("{} ascending", &[&heading])
                } else {
                    trf("{} descending", &[&heading])
                };
                format!(
                    "{said} · {}",
                    tr("Inspection only · File row order unchanged")
                )
            })
        });
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(div().w_48().child(Input::new(&table.filter).xsmall()))
                    .child(
                        button("table-edit", "Edit cell")
                            .disabled(!selected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let at = this.table_of(id).and_then(|table| table.selection);
                                if let Some(at) = at {
                                    this.edit_table_cell(id, at.focus, window, cx);
                                }
                            })),
                    )
                    .child(
                        button("table-copy", "Copy")
                            .disabled(!selected)
                            .on_click(cx.listener(move |this, _, _, cx| this.copy_cells(id, cx))),
                    )
                    .child(button("table-paste", "Paste").disabled(!selected).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.paste_clipboard(id, window, cx);
                        }),
                    ))
                    .child(menu("table-rows-menu", "Rows", rows_menu))
                    .child(menu("table-columns-menu", "Columns", columns_menu))
                    .child(menu("table-sort-menu", "Sort", sort_menu))
                    .child(button("table-save", "Save").outline().on_click(cx.listener(
                        move |this, _, window, cx| {
                            if this.commit_cell(id, cx) {
                                this.save_file(window, cx);
                            }
                        },
                    ))),
            )
            .children(sorted.map(|said| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(said)
            }))
    }

    fn table_footer(id: Id, table: &Table, cx: &Context<Self>) -> Div {
        let choice = table.delimiter;
        let detected = table.detected;
        let label = match choice {
            Delimiter::Auto => trf("Auto ({})", &[delimiter_name(detected)]),
            Delimiter::Comma => format!("{} (,)", tr("Comma")),
            Delimiter::Semicolon => format!("{} (;)", tr("Semicolon")),
            Delimiter::Tab => tr("Tab").to_owned(),
        };
        let count = |many: &'static str, one: &'static str, count: usize| {
            trf(if count == 1 { one } else { many }, &[&count.to_string()])
        };
        let this = cx.weak_entity();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(count("{} rows", "{} row", table.rows()))
            .child(count("{} columns", "{} column", table.columns))
            .child(div().flex_1())
            .child(tr("Delimiter"))
            .child(
                Button::new(("table-delimiter", id))
                    .debug_selector(|| "table-delimiter".to_owned())
                    .label(label)
                    .ghost()
                    .xsmall()
                    .dropdown_menu(move |menu, _, _| {
                        let choices = [
                            (
                                Delimiter::Auto,
                                trf("Auto ({})", &[delimiter_name(detected)]),
                            ),
                            (Delimiter::Comma, format!("{} (,)", tr("Comma"))),
                            (Delimiter::Semicolon, format!("{} (;)", tr("Semicolon"))),
                            (Delimiter::Tab, tr("Tab").to_owned()),
                        ];
                        choices.into_iter().fold(menu, |menu, (to, label)| {
                            let this = this.clone();
                            menu.item(PopupMenuItem::new(label).checked(to == choice).on_click(
                                move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        this.choose_delimiter(id, to, cx);
                                    });
                                },
                            ))
                        })
                    }),
            )
    }

    fn choose_delimiter(&mut self, id: Id, delimiter: Delimiter, cx: &mut Context<Self>) {
        if !self.commit_cell(id, cx) {
            return;
        }
        if let Some(table) = self.table_of(id) {
            table.delimiter = delimiter;
            // Read it again.
            table.parsed = Parsed::Unread;
        }
        self.sync_table(id, cx);
    }

    fn sort_table(&mut self, id: Id, sort: Option<Sort>, cx: &mut Context<Self>) {
        if !self.commit_cell(id, cx) {
            return;
        }
        if let Some(table) = self.table_of(id) {
            table.sort = sort;
            table.selection = None;
            table.inspect();
            cx.notify();
        }
    }

    /// Show only the rows that hold `query`.
    pub(super) fn filter_table(&mut self, id: Id, query: String, cx: &mut Context<Self>) {
        if !self.commit_cell(id, cx) {
            return;
        }
        if let Some(table) = self.table_of(id) {
            table.query = query;
            table.selection = None;
            table.inspect();
            cx.notify();
        }
    }
}

fn number_width(rows: usize) -> f32 {
    let digits = u16::try_from(rows.to_string().len()).unwrap_or(8);
    f32::from(digits).mul_add(8.0, 16.0).max(48.0)
}

fn is_web_address(value: &str) -> bool {
    let lower = value.get(..8).unwrap_or(value).to_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !value.contains(char::is_whitespace)
}

fn rows_menu(menu: PopupMenu, id: Id, this: &WeakEntity<Workbench>, cx: &App) -> PopupMenu {
    let Some(table) = this
        .upgrade()
        .and_then(|this| this.read(cx).files.iter().find(|file| file.id == id))
        .and_then(|file| file.table.as_ref())
    else {
        return menu;
    };
    let shown = table.shown.as_ref().map(|shown| shown.as_slice());
    let source = table
        .selection
        .and_then(|selection| source_row(selection.focus.row, shown))
        .unwrap_or(0);
    let records = table.records();
    let none = Workbench::selected_rows(table).is_empty();
    let columns = table.columns;
    let insert = |label: &'static str, at: usize| {
        let this = this.clone();
        PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| {
                let rows = vec![vec![String::new(); columns]];
                this.change_table(id, &Mutation::InsertRows { at, rows }, window, cx);
            });
        })
    };
    let below = if source == 0 {
        1
    } else {
        (source + 1).min(records)
    };
    let delete = {
        let this = this.clone();
        PopupMenuItem::new(tr("Delete selected rows"))
            .disabled(none)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.delete_table_rows(id, window, cx));
            })
    };
    menu.item(insert("Insert row above", source.max(1).min(records)))
        .item(insert("Insert row below", below.min(records)))
        .item(delete)
}

fn columns_menu(menu: PopupMenu, id: Id, this: &WeakEntity<Workbench>, cx: &App) -> PopupMenu {
    let Some(table) = this
        .upgrade()
        .and_then(|this| this.read(cx).files.iter().find(|file| file.id == id))
        .and_then(|file| file.table.as_ref())
    else {
        return menu;
    };
    let selected = table.selection.is_some();
    let column = table
        .selection
        .map_or(0, |selection| selection.focus.column);
    let columns = table.columns;
    let label = trf("Column {}", &[&(columns + 1).to_string()]);
    let change = |name: &'static str, mutation: Mutation| {
        let this = this.clone();
        PopupMenuItem::new(tr(name)).on_click(move |_, window, cx| {
            let _ = this.update(cx, |this, cx| {
                this.change_table(id, &mutation, window, cx);
            });
        })
    };
    let delete = {
        let this = this.clone();
        PopupMenuItem::new(tr("Delete selected columns"))
            .disabled(!selected)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.delete_table_columns(id, window, cx));
            })
    };
    menu.item(change(
        "Insert column before",
        Mutation::InsertColumn {
            at: column,
            label: label.clone(),
        },
    ))
    .item(change(
        "Insert column after",
        Mutation::InsertColumn {
            at: columns.min(column + 1),
            label,
        },
    ))
    .item(
        change(
            "Move column left",
            Mutation::MoveColumn {
                from: column,
                to: column.saturating_sub(1),
            },
        )
        .disabled(!selected || column == 0),
    )
    .item(
        change(
            "Move column right",
            Mutation::MoveColumn {
                from: column,
                to: column + 1,
            },
        )
        .disabled(!selected || column + 1 >= columns),
    )
    .item(delete)
}

fn sort_menu(menu: PopupMenu, id: Id, this: &WeakEntity<Workbench>, cx: &App) -> PopupMenu {
    let Some(table) = this
        .upgrade()
        .and_then(|this| this.read(cx).files.iter().find(|file| file.id == id))
        .and_then(|file| file.table.as_ref())
    else {
        return menu;
    };
    let column = table
        .selection
        .map_or(0, |selection| selection.focus.column);
    let sorted = table.sort.is_some();
    let item = |name: &'static str, sort: Option<Sort>| {
        let this = this.clone();
        PopupMenuItem::new(tr(name)).on_click(move |_, _, cx| {
            let _ = this.update(cx, |this, cx| this.sort_table(id, sort, cx));
        })
    };
    let ascending = |ascending| Some(Sort { column, ascending });
    menu.item(item("Sort selected column ascending", ascending(true)))
        .item(item("Sort selected column descending", ascending(false)))
        .item(item("Original row order", None).disabled(!sorted))
}

#[cfg(test)]
mod tests;
