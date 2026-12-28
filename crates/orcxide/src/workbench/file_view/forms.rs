// The filling in of a PDF's fields, and that a filled in tab is unsaved until Ctrl+S or autosave writes it, follow
// Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/pdf/use-pdf-form-editing.ts
//   src/renderer/src/components/editor/pdf/pdf-form-draft.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The fields of a PDF, filled in on its pages. See `crate::pdf_form` for the file.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use lopdf::ObjectId;

use super::super::{Id, Workbench};
use super::{Outside, external};
use crate::i18n::{tr, trf};
use crate::pdf_form::{self, Form, Kind, OFF, Widget};

enum Typed {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

/// The form of the PDF of a tab, with what was filled in.
pub(super) struct Filled {
    form: Form,
    /// The file as it was read or written last.
    bytes: Vec<u8>,
    now: BTreeMap<ObjectId, String>,
    typed: BTreeMap<ObjectId, Typed>,
    /// Counts the changes, so that autosave waits for them to stop.
    changes: usize,
    _events: Vec<Subscription>,
}

impl Filled {
    /// Whether something was filled in that the file does not hold.
    pub(super) fn unsaved(&self) -> bool {
        self.now != self.form.values
    }
}

/// A line of a field ends with a carriage return in many files.
fn lines(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\r', "\n")
}

/// Write `bytes` to the file at `path` as a whole: a half written PDF cannot be opened.
fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // A link stays a link to the file.
    let path = fs::canonicalize(path)?;
    let mut beside = path.clone().into_os_string();
    beside.push(".orcxide-saving");
    fs::copy(&path, &beside)?;
    let written = fs::write(&beside, bytes).and_then(|()| fs::rename(&beside, &path));
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written
}

impl Workbench {
    /// Make the fields of a PDF that was read, when it has any.
    pub(in crate::workbench) fn take_form(
        &mut self,
        id: Id,
        (bytes, form): (Vec<u8>, Form),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if form.widgets.is_empty() {
            return;
        }
        let (mut typed, mut events) = (BTreeMap::new(), Vec::new());
        for widget in &form.widgets {
            let field = widget.field;
            let Kind::Text {
                multiline,
                password,
                most,
            } = widget.kind
            else {
                continue;
            };
            if typed.contains_key(&field) {
                continue;
            }
            let value = lines(&form.values[&field]);
            let changed = move |this: &mut Self,
                                said: String,
                                window: &mut Window,
                                cx: &mut Context<Self>| {
                let said = match most {
                    Some(most) => said.chars().take(most).collect(),
                    None => said,
                };
                this.fill_field(id, field, &said, window, cx);
            };
            let input = if multiline {
                let input = cx.new(|cx| TextareaState::new(window, cx).default_value(value));
                events.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            changed(this, input.read(cx).value().to_string(), window, cx);
                        }
                    },
                ));
                Typed::Lines(input)
            } else {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(value)
                        .masked(password)
                });
                events.push(cx.subscribe_in(
                    &input,
                    window,
                    move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            changed(this, input.read(cx).value().to_string(), window, cx);
                        }
                    },
                ));
                Typed::Line(input)
            };
            typed.insert(field, input);
        }
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.form = Some(Box::new(Filled {
                now: form.values.clone(),
                form,
                bytes,
                typed,
                changes: 0,
                _events: events,
            }));
        }
    }

    /// Take what was filled into a field of a tab.
    pub(in crate::workbench) fn fill_field(
        &mut self,
        id: Id,
        field: ObjectId,
        value: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let autosave = self.autosave;
        let delay = self.editing.autosave_delay();
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let Some(filled) = &mut file.form else {
            return;
        };
        // What says the same as the file is what the file says.
        let value = match filled.form.values.get(&field) {
            Some(held) if lines(held) == value => held.clone(),
            _ => value.replace('\n', "\r"),
        };
        if filled.now.get(&field) == Some(&value) {
            return;
        }
        filled.now.insert(field, value);
        filled.changes += 1;
        let changes = filled.changes;
        // A file that is filled in is more than looked at.
        file.preview = false;
        file.said = None;
        cx.notify();
        if !autosave {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let quiet = this.files.iter().any(|file| {
                    file.id == id
                        && file.outside == Outside::Same
                        && file.form.as_ref().is_some_and(|f| f.changes == changes)
                });
                if quiet && this.autosave {
                    this.write_form(id, cx);
                }
            });
        })
        .detach();
    }

    /// Write what was filled in to the file, and say whether that was done.
    pub(in crate::workbench) fn write_form(&mut self, id: Id, cx: &mut Context<Self>) -> bool {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return false;
        };
        let Some(filled) = &mut file.form else {
            return false;
        };
        if !filled.unsaved() {
            return true;
        }
        cx.notify();
        // An agent may have written it in the meantime.
        if fs::read(&file.path).is_ok_and(|held| held != filled.bytes) {
            file.outside = Outside::Changed;
            file.said =
                Some(tr("Changed on disk since it was read: reload to see that, then save").into());
            return false;
        }
        let written =
            pdf_form::fill(&filled.bytes, &filled.form, &filled.now).and_then(|written| {
                let saved = if file.path.exists() {
                    replace(&file.path, &written)
                } else {
                    fs::write(&file.path, &written)
                };
                saved.map(|()| written).map_err(|error| error.to_string())
            });
        match written {
            Ok(written) => {
                filled.bytes = written;
                filled.form.values = filled.now.clone();
                file.outside = Outside::Same;
                // The tab is not read again for its own writing.
                file.stamp = external::stamp(&file.path);
                file.preview = false;
                file.said = Some(tr("Saved").into());
                true
            }
            Err(error) => {
                file.said = Some(trf("Not saved: {}", &[&error]).into());
                false
            }
        }
    }

    /// The fields of one page, over its picture, which is shown at `scale` times its size in pixels.
    pub(super) fn form_layer(
        id: Id,
        filled: &Filled,
        page: usize,
        scale: f32,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        // A point is 1/72 of an inch, and a pixel of the screen 1/96.
        let each = scale * 96.0 / 72.0;
        let widgets = filled.form.widgets.iter().enumerate();
        widgets
            .filter(|(_, widget)| widget.page == page)
            .map(|(at, widget)| {
                let [left, top, width, height] = widget.area.map(|n| n * each);
                // Paper is white, whatever the theme.
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .overflow_hidden()
                    .bg(white())
                    .text_color(black())
                    .border_1()
                    .border_color(cx.theme().primary.opacity(0.5))
                    .child(Self::form_control(
                        id,
                        filled,
                        at,
                        widget,
                        (height, scale),
                        cx,
                    ))
                    .into_any_element()
            })
            .collect()
    }

    fn form_control(
        id: Id,
        filled: &Filled,
        at: usize,
        widget: &Widget,
        // How high the field is shown, and the scale of its page.
        (height, scale): (f32, f32),
        cx: &Context<Self>,
    ) -> AnyElement {
        let field = widget.field;
        // Within the border, and all of it takes the pointer.
        let (inner, size) = (px(height - 2.0), px((height * 0.6).min(14.0 * scale)));
        let value = filled.now.get(&field).cloned().unwrap_or_default();
        let pressed = |on: &str, round: bool, toggles: bool| {
            let is = value == on;
            let next = if is && toggles { OFF } else { on }.to_owned();
            div()
                .id(("pdf-button", at))
                .debug_selector(move || format!("pdf-button-{at}"))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .children(is.then(|| {
                    let mark = div().size(px(height * 0.5)).bg(black());
                    if round { mark.rounded_full() } else { mark }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.fill_field(id, field, &next, window, cx);
                }))
                .into_any_element()
        };
        match &widget.kind {
            Kind::Check { on } => pressed(on, false, true),
            Kind::Radio { on } => pressed(on, true, false),
            Kind::Text { .. } => match filled.typed.get(&field) {
                Some(Typed::Line(input)) => Input::new(input)
                    .appearance(false)
                    .xsmall()
                    .h(inner)
                    .text_size(size)
                    .into_any_element(),
                Some(Typed::Lines(input)) => Textarea::new(input)
                    .appearance(false)
                    .xsmall()
                    .h(inner)
                    .text_size(size)
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Kind::Choice { options } => {
                let shown = options.iter().find(|(held, _)| *held == value);
                let shown = shown.map_or_else(|| value.clone(), |(_, shown)| shown.clone());
                let (options, workbench) = (options.clone(), cx.weak_entity());
                Button::new(("pdf-choice", at))
                    .ghost()
                    .xsmall()
                    .w_full()
                    .h(inner)
                    .text_size(size)
                    .label(shown)
                    .icon(IconName::ChevronDown)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (held, shown) in &options {
                            let (held, workbench) = (held.clone(), workbench.clone());
                            menu = menu.item(PopupMenuItem::new(shown.clone()).on_click(
                                move |_, window, cx| {
                                    let held = held.clone();
                                    let _ = workbench.update(cx, |this, cx| {
                                        this.fill_field(id, field, &held, window, cx);
                                    });
                                },
                            ));
                        }
                        menu
                    })
                    .into_any_element()
            }
        }
    }
}
