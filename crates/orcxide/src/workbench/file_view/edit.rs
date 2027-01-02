//! Editing a Markdown file in its preview: the source of one block at a time, in a field under the preview, and the
//! check boxes of its task lists. What is typed goes into the editor of the file, which saves it.

use std::fs;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::SpellChecker;
use gpui_kit::component::input::{
    EditorState, Enter, IndentInline, InputEvent, MoveDown, MoveUp, OutdentInline, Textarea,
    TextareaState,
};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::operations;

use super::super::Workbench;
use super::formatting::kept;
use super::rich::{self, Command};
use super::rich_table;
use super::{Content, reading};
use crate::i18n::tr;
use crate::layout::Id;
use crate::pictures;

/// The block whose source is being edited.
pub(super) struct Editing {
    /// Where it is in the source, in bytes, and what it says there.
    range: Range<usize>,
    said: String,
    input: Entity<TextareaState>,
    /// The row of the slash menu that the arrows are on.
    row: usize,
    /// Where the slash is whose menu was put away.
    put_away: Option<usize>,
    _events: Subscription,
}

/// The block that `offset` is in, or else the one before it. The empty start of a document without blocks.
fn block_at(blocks: &[Range<usize>], offset: usize) -> Range<usize> {
    blocks
        .iter()
        .take_while(|block| block.start <= offset)
        .last()
        .or_else(|| blocks.first())
        .cloned()
        .unwrap_or(0..0)
}

impl Workbench {
    fn editor_of(&self, id: Id) -> Option<Entity<EditorState>> {
        match &self.files.iter().find(|file| file.id == id)?.content {
            Content::Text { editor, .. } => Some(editor.clone()),
            _ => None,
        }
    }

    /// Put `new` where the source of the file of `id` says `old` at `range`. False when it says something else there.
    fn replace_source(
        &mut self,
        id: Id,
        range: Range<usize>,
        old: &str,
        new: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editor) = self.editor_of(id) else {
            return false;
        };
        if editor.read(cx).value().get(range.clone()) != Some(old) {
            return false;
        }
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(new.to_owned(), window, cx);
        });
        let text = editor.read(cx).value().to_string();
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(reading) = file.and_then(|file| file.reading.as_mut()) {
            reading.set_text(text, cx);
        }
        cx.notify();
        true
    }

    /// The source of the file of `id`, where the block of its preview that is under `point` is in it, and where in
    /// it the point is.
    pub(super) fn block_under(
        &self,
        id: Id,
        point: Point<Pixels>,
        cx: &App,
    ) -> Option<(String, Range<usize>, usize)> {
        let text = self.editor_of(id)?.read(cx).value().to_string();
        let file = self.files.iter().find(|file| file.id == id)?;
        let reading = file.reading.as_ref()?;
        // The preview may still show what was there before.
        let offset = match reading.state.read(cx).source_offset_for_point(point) {
            Some(hit) if reading.text == text => reading.shown.back(hit.offset()),
            None if text.is_empty() => 0,
            _ => return None,
        };
        let range = block_at(&reading::blocks(&text), offset);
        Some((text, range, offset))
    }

    /// Edit the block of the preview that is under `point`.
    pub(super) fn edit_block(
        &mut self,
        id: Id,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((text, range, offset)) = self.block_under(id, point, cx) else {
            return;
        };
        let Some(said) = text.get(range.clone()).map(str::to_owned) else {
            return;
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 12)
                .default_value(said.clone())
        });
        let events = cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(editing) = this.editing_of(id) {
                    editing.row = 0;
                }
                this.apply_edit(id, window, cx);
            }
        });
        if self.editing.config.markdown_spellcheck {
            let checker = Rc::new(crate::spelling::System) as Rc<dyn SpellChecker>;
            input.update(cx, |input, cx| input.set_spell_checker(Some(checker), cx));
        }
        // The cursor where the block was pressed.
        let cursor = offset.saturating_sub(range.start).min(said.len());
        input.update(cx, |input, cx| {
            input.set_selected_range(cursor..cursor, cx);
            input.focus(window, cx);
        });
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(reading) = file.and_then(|file| file.reading.as_mut()) {
            reading.editing = Some(Editing {
                range,
                said,
                input,
                row: 0,
                put_away: None,
                _events: events,
            });
        }
        cx.notify();
    }

    /// Read the block that is being edited again, after the formatter rewrote the file from `old` to `new`, so that
    /// what is typed next still goes into it.
    pub(super) fn follow_block(
        &mut self,
        id: Id,
        old: &str,
        new: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        let Some(reading) = file.and_then(|file| file.reading.as_mut()) else {
            return;
        };
        let Some(editing) = reading.editing.as_mut() else {
            return;
        };
        // A formatter moves and rewrites blocks, but keeps their order.
        let at = reading::blocks(old)
            .iter()
            .take_while(|block| block.start <= editing.range.start)
            .count()
            .saturating_sub(1);
        let range = reading::blocks(new).get(at).cloned();
        let Some((range, said)) = range.and_then(|r| Some((r.clone(), new.get(r)?.to_owned())))
        else {
            reading.editing = None;
            return;
        };
        let before = std::mem::replace(&mut editing.said, said.clone());
        editing.range = range;
        reading.set_text(new.to_owned(), cx);
        if let Some(editing) = reading.editing.as_ref() {
            editing.input.update(cx, |input, cx| {
                let at = kept(input.cursor(), &before, &said);
                input.replace_all(said, window, cx);
                input.set_selected_range(at..at, cx);
            });
        }
    }

    /// Put what the field of the block has into the file.
    fn apply_edit(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.files.iter().find(|file| file.id == id);
        let Some(editing) = file.and_then(|file| file.reading.as_ref()?.editing.as_ref()) else {
            return;
        };
        let new = editing.input.read(cx).value().to_string();
        let (range, said) = (editing.range.clone(), editing.said.clone());
        if new == said {
            return;
        }
        let replaced = self.replace_source(id, range.clone(), &said, &new, window, cx);
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(reading) = file.and_then(|file| file.reading.as_mut()) {
            match &mut reading.editing {
                Some(editing) if replaced => {
                    editing.range = range.start..range.start + new.len();
                    editing.said = new;
                }
                // The file is not as it was: nothing of it is written over.
                _ => reading.editing = None,
            }
        }
    }

    /// Save a pasted picture beside the document and link it where the cursor is; false when the clipboard holds none,
    /// so that its text is pasted.
    pub(in super::super) fn paste_into_block(
        &mut self,
        id: Id,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(picture) = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(picture) => Some(picture),
            _ => None,
        }) else {
            return false;
        };
        let file = self.files.iter().find(|file| file.id == id);
        let Some((directory, input)) = file.and_then(|file| {
            let editing = file.reading.as_ref()?.editing.as_ref()?;
            Some((file.path.parent()?.to_path_buf(), editing.input.clone()))
        }) else {
            return false;
        };
        match pictures::save(&directory, picture, false) {
            Ok(saved) => {
                if let Some(name) = saved.file_name() {
                    let link = format!("![]({})", name.to_string_lossy());
                    input.update(cx, |input, cx| input.replace(link, window, cx));
                }
            }
            Err(error) => {
                self.sidebar
                    .report(format!("{}: {error}", directory.display()));
                cx.notify();
            }
        }
        true
    }

    pub(super) fn close_block(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(reading) = file.and_then(|file| file.reading.as_mut()) {
            reading.editing = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// A check box of a task list was pressed.
    pub(super) fn toggle_task(
        &mut self,
        id: Id,
        marker: Range<usize>,
        checked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.files.iter().find(|file| file.id == id);
        // The marker is of what the preview renders.
        let Some(reading) = file.and_then(|file| file.reading.as_ref()) else {
            return;
        };
        let marker = reading.shown.back(marker.start)..reading.shown.back(marker.end);
        let old = reading.text.get(marker.clone()).map(str::to_owned);
        if let Some(old) = old {
            let new = if checked { "[x]" } else { "[ ]" };
            self.replace_source(id, marker, &old, new, window, cx);
        }
    }

    fn editing_of(&mut self, id: Id) -> Option<&mut Editing> {
        let file = self.files.iter_mut().find(|file| file.id == id)?;
        file.reading.as_mut()?.editing.as_mut()
    }

    /// The slash menu of the field: where its slash is and what it offers.
    fn slash_menu(editing: &Editing, cx: &App) -> Option<(usize, Vec<&'static rich::Block>)> {
        let input = editing.input.read(cx);
        let selected = input.selected_range();
        if !selected.is_empty() {
            return None;
        }
        let text = input.value();
        let (start, query) = rich::slash(&text, selected.end)?;
        (editing.put_away != Some(start)).then(|| (start, rich::offered(query, &text, tr)))
    }

    /// Move in the slash menu. Whether there are rows to move among.
    fn step_slash(&mut self, id: Id, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(editing) = self.editing_of(id) else {
            return false;
        };
        let Some((_, rows)) = Self::slash_menu(editing, cx).filter(|(_, rows)| !rows.is_empty())
        else {
            return false;
        };
        let count = rows.len();
        editing.row = (editing.row + if down { 1 } else { count - 1 }) % count;
        cx.notify();
        true
    }

    /// Put the block of a row of the slash menu in place of what was typed for it; the marked row without `row`.
    /// Whether there was one.
    fn take_slash(
        &mut self,
        id: Id,
        row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(editing) = self.editing_of(id) else {
            return false;
        };
        let Some((start, rows)) = Self::slash_menu(editing, cx) else {
            return false;
        };
        let Some(block) = rows.get(row.unwrap_or(editing.row)) else {
            return false;
        };
        let (command, input) = (block.command, editing.input.clone());
        input.update(cx, |input, cx| {
            let end = input.selected_range().end;
            input.set_selected_range(start..end, cx);
            input.replace("", window, cx);
        });
        if command == Command::Image {
            self.apply_edit(id, window, cx);
            Self::pick_picture(id, window, cx);
        } else {
            self.format_block(id, command, window, cx);
        }
        true
    }

    /// Change what the field of the block has as a button of the rich editor of Orca would.
    pub(super) fn format_block(
        &mut self,
        id: Id,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rewrite_block(id, window, cx, |text, selected| {
            rich::allowed(command, text).then(|| rich::apply(command, text, selected))
        });
    }

    /// An action of the menus of a table; one that takes the table away closes the field.
    fn table_action(
        &mut self,
        id: Id,
        action: rich_table::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut gone = false;
        let done = self.rewrite_block(id, window, cx, |text, selected| {
            let made = rich_table::act(action, text, &selected);
            gone = made.as_ref().is_some_and(|(new, _)| new.is_empty());
            made
        });
        if gone {
            self.close_block(id, window, cx);
        }
        done
    }

    /// Change what the field of the block has and where its cursor is, and the file with it.
    fn rewrite_block(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&str, Range<usize>) -> Option<(String, Range<usize>)>,
    ) -> bool {
        let file = self.files.iter().find(|file| file.id == id);
        let Some(editing) = file.and_then(|file| file.reading.as_ref()?.editing.as_ref()) else {
            return false;
        };
        let input = editing.input.clone();
        let (text, selected) = {
            let input = input.read(cx);
            (input.value().to_string(), input.selected_range())
        };
        let Some((new, selected)) = change(&text, selected) else {
            return false;
        };
        input.update(cx, |input, cx| {
            if new != text {
                input.replace_all(new, window, cx);
            }
            input.set_selected_range(selected, cx);
            input.focus(window, cx);
        });
        self.apply_edit(id, window, cx);
        cx.notify();
        true
    }

    /// "Row actions" and "Column actions" of the table that is being edited.
    fn table_menus(id: Id, cx: &Context<Self>) -> Div {
        let menu = |name: &'static str,
                    icon: IconName,
                    tip: &'static str,
                    rows: [(&'static str, rich_table::Action); 4]| {
            let this = cx.weak_entity();
            Button::new(name)
                .debug_selector(move || name.to_owned())
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(tip))
                .dropdown_menu(move |menu, _, _| {
                    rows.into_iter().fold(menu, |menu, (label, action)| {
                        let this = this.clone();
                        let entry = PopupMenuItem::new(tr(label));
                        menu.item(entry.on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.table_action(id, action, window, cx);
                            });
                        }))
                    })
                })
        };
        let rows = [
            ("Insert row above", rich_table::Action::RowAbove),
            ("Insert row below", rich_table::Action::RowBelow),
            ("Delete row", rich_table::Action::DeleteRow),
            ("Delete table", rich_table::Action::Delete),
        ];
        let columns = [
            ("Insert column left", rich_table::Action::ColumnLeft),
            ("Insert column right", rich_table::Action::ColumnRight),
            ("Delete column", rich_table::Action::DeleteColumn),
            ("Delete table", rich_table::Action::Delete),
        ];
        div()
            .flex()
            .child(menu("md-rows", IconName::Rows3, "Row actions", rows))
            .child(menu(
                "md-columns",
                IconName::Columns3,
                "Column actions",
                columns,
            ))
    }

    /// Ask for a picture, copy it beside the document and link it where the cursor is.
    fn pick_picture(id: Id, window: &Window, cx: &Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = chosen.await else {
                return;
            };
            let Some(picture) = paths.pop() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.insert_picture(id, &picture, window, cx);
            });
        })
        .detach();
    }

    pub(in super::super) fn insert_picture(
        &mut self,
        id: Id,
        picture: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self.files.iter().find(|file| file.id == id);
        let Some((directory, input)) = file.and_then(|file| {
            let editing = file.reading.as_ref()?.editing.as_ref()?;
            Some((file.path.parent()?.to_path_buf(), editing.input.clone()))
        }) else {
            return;
        };
        match beside(&directory, picture) {
            Ok(name) => {
                let link = format!("![]({})", crate::bot_tool_oauth::encoded(&name));
                input.update(cx, |input, cx| {
                    input.replace(link, window, cx);
                    input.focus(window, cx);
                });
                self.apply_edit(id, window, cx);
            }
            Err(error) => {
                let failed = tr("Failed to insert image.");
                self.sidebar.report(format!("{failed} {error}"));
            }
        }
        cx.notify();
    }

    /// The buttons over the field of a block, in the order of the toolbar of Orca.
    fn toolbar(id: Id, text: &str, cx: &Context<Self>) -> Div {
        let item = |name: &'static str, icon: IconName, tip: &'static str, command: Command| {
            Button::new(name)
                .debug_selector(move || name.to_owned())
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(tr(tip))
                .disabled(!rich::allowed(command, text))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.format_block(id, command, window, cx);
                }))
        };
        let gap = || div().w(px(1.)).h_4().mx_1().bg(cx.theme().border);
        let picture = Button::new("md-image")
            .debug_selector(|| "md-image".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Image)
            .tooltip(tr("Image"))
            .on_click(cx.listener(move |_, _, window, cx| Self::pick_picture(id, window, cx)));
        let in_table = !rich::allowed(Command::Table, text);
        let insert = Self::insert_menu(id, in_table, cx);
        let table = in_table.then(|| Self::table_menus(id, cx));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .child(item(
                "md-text",
                IconName::Pilcrow,
                "Body text",
                Command::Text,
            ))
            .child(item(
                "md-h1",
                IconName::Heading1,
                "Heading 1",
                Command::Heading(1),
            ))
            .child(item(
                "md-h2",
                IconName::Heading2,
                "Heading 2",
                Command::Heading(2),
            ))
            .child(item(
                "md-h3",
                IconName::Heading3,
                "Heading 3",
                Command::Heading(3),
            ))
            .child(gap())
            .child(item("md-bold", IconName::Bold, "Bold", Command::Bold))
            .child(item(
                "md-italic",
                IconName::Italic,
                "Italic",
                Command::Italic,
            ))
            .child(item(
                "md-strike",
                IconName::Strikethrough,
                "Strike",
                Command::Strike,
            ))
            .child(gap())
            .child(item(
                "md-bullet",
                IconName::List,
                "Bullet list",
                Command::Bullet,
            ))
            .child(item(
                "md-numbered",
                IconName::ListOrdered,
                "Numbered list",
                Command::Numbered,
            ))
            .child(item(
                "md-check",
                IconName::ListTodo,
                "Checklist",
                Command::Check,
            ))
            .child(gap())
            .child(item("md-quote", IconName::Quote, "Quote", Command::Quote))
            .child(item("md-link", IconName::Link, "Link", Command::Link))
            .child(picture)
            .child(item("md-table", IconName::Table2, "Table", Command::Table))
            .child(insert)
            .children(table)
    }

    /// The menu of the toolbar for what has no button of its own; a table cell holds none of it.
    fn insert_menu(id: Id, in_table: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        Button::new("md-insert")
            .debug_selector(|| "md-insert".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .tooltip(tr("Insert"))
            .dropdown_menu(move |menu, _, _| {
                let rows = [
                    ("Code block", Command::CodeBlock),
                    ("Math", Command::Math),
                    ("Divider", Command::Divider),
                    ("Collapsible section", Command::Section),
                    ("Heading 4", Command::Heading(4)),
                    ("Heading 5", Command::Heading(5)),
                ];
                rows.into_iter().fold(menu, |menu, (label, command)| {
                    let this = this.clone();
                    let entry = PopupMenuItem::new(tr(label)).disabled(in_table);
                    menu.item(entry.on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.format_block(id, command, window, cx);
                        });
                    }))
                })
            })
    }

    /// The rows of the slash menu, under the field.
    fn slash_rows(id: Id, editing: &Editing, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let (_, rows) = Self::slash_menu(editing, cx)?;
        let muted = cx.theme().muted_foreground;
        let chosen = editing.row;
        let mut group = "";
        let mut list = div()
            .id("slash-menu")
            .debug_selector(|| "slash-menu".to_owned())
            .max_h_64()
            .overflow_y_scroll()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .p_1();
        if rows.is_empty() {
            return Some(list.child(div().text_color(muted).child(tr("No blocks found"))));
        }
        for (at, block) in rows.into_iter().enumerate() {
            if block.group != group {
                group = block.group;
                list = list.child(div().px_2().text_xs().text_color(muted).child(tr(group)));
            }
            list = list.child(
                div()
                    .id(("slash-row", at))
                    .debug_selector(move || format!("slash-row-{at}"))
                    .flex()
                    .gap_2()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(at == chosen, |row| row.bg(cx.theme().secondary))
                    .hover(|row| row.bg(cx.theme().secondary))
                    .child(tr(block.name))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(tr(block.about)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.take_slash(id, Some(at), window, cx);
                    })),
            );
        }
        Some(list)
    }

    /// The keys of the slash menu, which the field has no use of while it is shown.
    fn slash_keys(field: Div, id: Id, cx: &Context<Self>) -> Div {
        field
            .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                if this.step_slash(id, false, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                if this.step_slash(id, true, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, action: &Enter, window, cx| {
                if !action.shift && this.take_slash(id, None, window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Tab takes a row of the slash menu, and else goes on to the next cell of a table.
            .capture_action(cx.listener(move |this, _: &IndentInline, window, cx| {
                if this.take_slash(id, None, window, cx)
                    || this.table_action(id, rich_table::Action::NextCell, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(move |this, _: &OutdentInline, window, cx| {
                if this.table_action(id, rich_table::Action::PreviousCell, window, cx) {
                    cx.stop_propagation();
                }
            }))
    }

    /// The field of the block that is being edited.
    pub(super) fn edit_field(id: Id, editing: &Editing, cx: &Context<Self>) -> Div {
        let field = div()
            .debug_selector(|| "block-field".to_owned())
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            // Before the field takes the key for itself.
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.escape_block(id, window, cx);
                }
            }))
            .child(Self::toolbar(id, &editing.input.read(cx).value(), cx))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("The source of this part — Esc closes")),
            )
            .child(Textarea::new(&editing.input).on_paste({
                let this = cx.weak_entity();
                move |item, window, cx| {
                    this.update(cx, |this, cx| this.paste_into_block(id, item, window, cx))
                        .unwrap_or(false)
                }
            }))
            .children(Self::slash_rows(id, editing, cx));
        Self::slash_keys(field, id, cx)
    }

    /// Escape: the slash menu is put away first, and then the field.
    fn escape_block(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing_of(id)
            && let Some((start, _)) = Self::slash_menu(editing, cx)
        {
            editing.put_away = Some(start);
            cx.notify();
            return;
        }
        self.close_block(id, window, cx);
    }
}

/// Copy `file` into `directory` unless it is in it, under a name that is free there; the name.
fn beside(directory: &Path, file: &Path) -> io::Result<String> {
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(io::ErrorKind::InvalidFilename)?;
    if file.parent() == Some(directory) {
        return Ok(name.to_owned());
    }
    // Read first: what cannot be read leaves no empty file behind.
    let mut read = fs::File::open(file)?;
    for copy in 0..10_000 {
        let name = match copy {
            0 => name.to_owned(),
            _ => operations::copy_name(name, copy),
        };
        let made = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(&name));
        match made {
            Ok(mut written) => {
                io::copy(&mut read, &mut written)?;
                return Ok(name);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::{beside, block_at};

    #[test]
    fn a_picture_is_copied_beside_the_document_and_writes_over_nothing() {
        let root = std::env::temp_dir().join(format!("orcxide-mdpick-{}", std::process::id()));
        let (here, there) = (root.join("docs"), root.join("elsewhere"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&here).expect("directory");
        std::fs::create_dir_all(&there).expect("directory");
        std::fs::write(here.join("a.png"), b"held").expect("write");
        std::fs::write(there.join("a.png"), b"new").expect("write");
        assert_eq!(
            beside(&here, &there.join("a.png")).expect("copied"),
            "a copy.png"
        );
        assert_eq!(std::fs::read(here.join("a.png")).expect("read"), b"held");
        assert_eq!(
            std::fs::read(here.join("a copy.png")).expect("read"),
            b"new"
        );
        assert_eq!(
            beside(&here, &here.join("a.png")).expect("its own"),
            "a.png"
        );
        assert!(beside(&here, &there.join("gone.png")).is_err());
        assert!(!here.join("gone.png").exists());
        std::fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn a_place_is_in_its_block_or_after_the_one_before() {
        let blocks = [2..5, 7..9];
        for (offset, block) in [(0, 2..5), (3, 2..5), (6, 2..5), (7, 7..9), (20, 7..9)] {
            assert_eq!(block_at(&blocks, offset), block, "{offset}");
        }
        assert_eq!(block_at(&[], 3), 0..0);
    }
}
