// Hiding and sizing the columns follows Orca (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/renderer/src/components/github-project/table/columns.ts
//   src/renderer/src/components/github-project/table/column-widths.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which columns of a view are shown, and how wide each is, as the user left them.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::Opened;
use super::kept::Kept;
use crate::github::projects::{Field, TYPE};
use crate::i18n::tr;
use crate::workbench::Workbench;

/// The narrowest a column is made.
const NARROWEST: f32 = 60.;
/// What is between two columns, and before the first.
pub(super) const GAP: f32 = 8.;

/// The column whose edge is being dragged.
#[derive(Debug, Clone)]
pub(super) struct Resizing {
    pub(super) field: String,
}

/// How wide the column of a field is when nobody made it otherwise.
fn usual(field: &Field) -> f32 {
    match field.data_type.as_str() {
        "TITLE" => 360.,
        TYPE => 70.,
        _ => 140.,
    }
}

/// The fields of the view that are not hidden, with their place among all of them.
pub(super) fn shown<'a>(kept: &Kept, open: &'a Opened) -> Vec<(usize, &'a Field, f32)> {
    let Some(view) = open.view() else {
        return Vec::new();
    };
    let address = open.address();
    let hidden = kept.hidden.get(&address);
    let widths = kept.widths.get(&address);
    view.fields
        .iter()
        .enumerate()
        .filter(|(_, field)| hidden.is_none_or(|hidden| !hidden.contains(&field.id)))
        .map(|(at, field)| {
            let width = widths.and_then(|widths| widths.get(&field.id));
            (at, field, width.copied().unwrap_or_else(|| usual(field)))
        })
        .collect()
}

impl Workbench {
    /// Write what is kept of the Projects view, and say when it cannot be.
    pub(super) fn save_projects(&mut self) {
        let Some(file) = &self.projects.kept else {
            return;
        };
        if let Err(error) = self.projects.layout.write(&file.with_extension("json")) {
            self.projects.said = Some(error.to_string().into());
        }
    }

    fn toggle_column(&mut self, field: String, cx: &mut Context<Self>) {
        let Some(open) = &self.projects.open else {
            return;
        };
        let address = open.address();
        let hidden = self.projects.layout.hidden.entry(address).or_default();
        if !hidden.remove(&field) {
            hidden.insert(field);
        }
        self.save_projects();
        cx.notify();
    }

    /// Make the column of `field` as wide as the pointer is from its left edge; `at` is the pointer within the table.
    pub(super) fn resize_column(&mut self, field: &str, at: f32, cx: &mut Context<Self>) {
        let Some(open) = &self.projects.open else {
            return;
        };
        let mut left = GAP;
        let columns = shown(&self.projects.layout, open);
        for (_, column, width) in columns {
            if column.id == field {
                let address = open.address();
                let widths = self.projects.layout.widths.entry(address).or_default();
                widths.insert(field.to_owned(), (at - left).max(NARROWEST));
                break;
            }
            left += width + GAP;
        }
        cx.notify();
    }

    /// The menu that hides columns and shows them again. The title stays.
    pub(super) fn columns_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let open = self.projects.open.as_ref()?;
        let view = open.view()?;
        let hidden = self.projects.layout.hidden.get(&open.address());
        let columns: Vec<(String, String, bool)> = view
            .fields
            .iter()
            .filter(|field| field.data_type != "TITLE")
            .map(|field| {
                let on = hidden.is_none_or(|hidden| !hidden.contains(&field.id));
                (field.id.clone(), field.name.clone(), on)
            })
            .collect();
        let workbench = cx.weak_entity();
        let menu = Button::new("project-columns")
            .debug_selector(|| "project-columns".to_owned())
            .label(tr("Columns"))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                columns.iter().fold(menu, |menu, (field, name, on)| {
                    let (workbench, field) = (workbench.clone(), field.clone());
                    let item = PopupMenuItem::new(name.clone()).checked(*on);
                    menu.item(item.on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.toggle_column(field.clone(), cx);
                        });
                    }))
                })
            });
        Some(div().child(menu))
    }
}
