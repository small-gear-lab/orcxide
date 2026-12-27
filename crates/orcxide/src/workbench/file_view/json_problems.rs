// The button that counts what the schema of a JSON file finds wrong, and its list, follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/editor/monaco/JsonSchemaProblems.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
//! "JSON problems", at the foot of the editor of a JSON file.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::highlighter::DiagnosticSeverity;
use gpui_kit::component::input::Position;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use super::{Content, FileView, kind};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// No more than these are listed.
const SHOWN: usize = 100;

#[derive(Clone)]
struct Row {
    line: u32,
    column: u32,
    error: bool,
    message: SharedString,
}

/// What is wrong in the file: what its server says, or else what the check against its schema found.
fn rows(file: &FileView, cx: &App) -> Vec<Row> {
    let Content::Text { editor, .. } = &file.content else {
        return Vec::new();
    };
    if kind(&file.path) != "json" {
        return Vec::new();
    }
    let said: Vec<Row> = editor.read(cx).diagnostics().map_or_default(|marks| {
        marks
            .iter()
            .map(|mark| Row {
                line: mark.diagnostic.range.start.line + 1,
                column: mark.diagnostic.range.start.character + 1,
                error: matches!(mark.severity, DiagnosticSeverity::Error),
                message: mark.message.clone(),
            })
            .collect()
    });
    if !said.is_empty() {
        return said;
    }
    file.problems
        .1
        .iter()
        .map(|problem| Row {
            line: problem.line,
            column: problem.column,
            error: true,
            message: problem.message.clone().into(),
        })
        .collect()
}

fn mark(error: bool, cx: &App) -> Icon {
    let (icon, color) = if error {
        (IconName::CircleAlert, cx.theme().danger)
    } else {
        (IconName::TriangleAlert, cx.theme().warning)
    };
    Icon::new(icon).size_3p5().text_color(color)
}

impl Workbench {
    pub(super) fn json_problems(file: &FileView, cx: &Context<Self>) -> Option<impl IntoElement> {
        let rows = rows(file, cx);
        if rows.is_empty() {
            return None;
        }
        let Content::Text { editor, .. } = &file.content else {
            return None;
        };
        let editor = editor.clone();
        let total = rows.len();
        let label = format!("{} ({total})", tr("JSON problems"));
        let trigger = Button::new(("json-problems", file.id))
            .debug_selector(|| "json-problems".to_owned())
            .outline()
            .small()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(mark(rows.iter().any(|row| row.error), cx))
                    .child(label),
            );
        let list = Popover::new(("json-problems-list", file.id))
            .anchor(Anchor::BottomRight)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let muted = cx.theme().muted_foreground;
                let hover = cx.theme().accent;
                let listed = rows.iter().take(SHOWN).enumerate().map(|(at, row)| {
                    let (editor, popover, row) = (editor.clone(), popover.clone(), row.clone());
                    let position =
                        Position::new(row.line.saturating_sub(1), row.column.saturating_sub(1));
                    div()
                        .id(("json-problem", at))
                        .debug_selector(move || format!("json-problem-{at}"))
                        .flex()
                        .items_start()
                        .gap_2()
                        .p_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |row| row.bg(hover))
                        .child(mark(row.error, cx))
                        .child(
                            div()
                                .text_color(muted)
                                .child(format!("{}:{}", row.line, row.column)),
                        )
                        .child(div().flex_1().min_w_0().child(row.message))
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            let editor = editor.clone();
                            // After the list has given the keys back.
                            window.defer(cx, move |window, cx| {
                                editor.update(cx, |editor, cx| {
                                    editor.set_cursor_position(position, window, cx);
                                    editor.focus(window, cx);
                                });
                            });
                        })
                });
                div()
                    .w(px(384.))
                    .flex()
                    .flex_col()
                    .text_xs()
                    .child(
                        div()
                            .id("json-problem-rows")
                            .max_h(px(256.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .children(listed),
                    )
                    .children((total > SHOWN).then(|| {
                        div().pt_1().text_color(muted).child(trf(
                            "Showing first {} of {}",
                            &[&SHOWN.to_string(), &total.to_string()],
                        ))
                    }))
            });
        Some(div().absolute().right_5().bottom_5().child(list))
    }
}
