//! Choosing the issue that one is closed as a duplicate of.
//!
//! Follows Orca (<https://github.com/stablyai/orca>, commit ac959917bc5a):
//! src/renderer/src/components/github-item-dialog/edit-item-fields/gh-edit-section-status-popover.tsx and
//! src/renderer/src/components/task-page/github/issue-status/task-page-github-status-actions.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Open;
use crate::github::item::{Detail, clean};
use crate::github::items::Kind;
use crate::github::write::{Reason, Write};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::write::Field;

/// The choice of the other issue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::workbench) struct Picker {
    /// What is wrong with what was typed.
    pub(in crate::workbench) wrong: Option<&'static str>,
}

/// The number in what was typed, or what is wrong with it.
fn chosen(typed: &str, current: u64) -> Result<u64, &'static str> {
    let typed = typed.trim();
    let typed = typed.strip_prefix('#').unwrap_or(typed).trim();
    if typed.is_empty() {
        return Err("Enter an issue number in this repository.");
    }
    if !typed.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("Use a whole issue number.");
    }
    match typed.parse() {
        Ok(0) | Err(_) => Err("Use a positive issue number."),
        Ok(number) if number == current => Err("Choose a different issue."),
        Ok(number) => Ok(number),
    }
}

impl Workbench {
    pub(in crate::workbench) fn pick_duplicate(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.review.open else {
            return;
        };
        open.duplicate = Some(Picker::default());
        let key = Field::Duplicate(open.target.clone());
        let made = !self.review.lines.contains_key(&key);
        let field = self.line_field(key, window, cx);
        if made {
            // The list is narrowed as it is typed in, and Enter takes the number.
            cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.close_as_typed(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
        }
        field.update(cx, |input, cx| {
            input.set_placeholder(tr("Search issues"), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn close_as_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.review.open else {
            return;
        };
        let typed = self.written(&Field::Duplicate(open.target.clone()), cx);
        match chosen(&typed, open.target.number) {
            Ok(number) => self.close_as_duplicate_of(number, window, cx),
            Err(wrong) => {
                if let Some(open) = &mut self.review.open {
                    open.duplicate = Some(Picker { wrong: Some(wrong) });
                    cx.notify();
                }
            }
        }
    }

    fn close_as_duplicate_of(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.review.open else {
            return;
        };
        open.duplicate = None;
        let write = Write::Close {
            target: open.target.clone(),
            reason: Some(Reason::Duplicate(number)),
        };
        let directory = open.directory.clone();
        self.ask_write(write, directory, window, cx);
        cx.notify();
    }

    /// The field, the number that was typed and the listed issues of the repository.
    pub(in crate::workbench) fn duplicate_picker(
        &self,
        open: &Open,
        detail: &Detail,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let picker = open.duplicate.filter(|_| detail.state == "OPEN")?;
        let target = &open.target;
        let key = Field::Duplicate(target.clone());
        let field = self.review.lines.get(&key)?;
        let typed = self.written(&key, cx);
        let number = chosen(&typed, target.number).ok();
        let words = typed.trim().trim_start_matches('#').to_lowercase();
        let here = format!(
            "https://{}/{}/{}/issues/",
            target.host, target.owner, target.name
        );
        let row = |at: &'static str, index: usize, said: String, number: u64| {
            div()
                .id((at, index))
                .debug_selector(move || format!("{at}-{index}"))
                .flex_none()
                .px_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().muted))
                .child(said)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_as_duplicate_of(number, window, cx);
                }))
        };
        let listed: Vec<_> = (self.tasks.items.iter())
            .filter(|item| item.kind == Kind::Issue && item.number != target.number)
            .filter(|item| item.url.starts_with(&here))
            .filter(|item| {
                words.is_empty()
                    || item.title.to_lowercase().contains(&words)
                    || item.number.to_string().contains(&words)
            })
            .enumerate()
            .map(|(index, item)| {
                let said = format!("#{} {}", item.number, clean(&item.title));
                row("duplicate-issue", index, said, item.number)
            })
            .collect();
        let none = number.is_none() && listed.is_empty();
        let back = button("duplicate-back", tr("Back"), false, cx)
            .debug_selector(|| "duplicate-back".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(open) = &mut this.review.open {
                    open.duplicate = None;
                    cx.notify();
                }
            }));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div().flex().items_center().gap_2().child(back).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Close as duplicate")),
                    ),
                )
                .child(Input::new(field))
                .children(
                    picker
                        .wrong
                        .map(|wrong| div().text_color(cx.theme().danger).child(tr(wrong))),
                )
                .child(
                    div()
                        .id("duplicate-list")
                        .flex()
                        .flex_col()
                        .max_h_40()
                        .overflow_y_scroll()
                        .children(number.map(|number| {
                            let said = trf("Use issue #{}", &[&number.to_string()]);
                            row("duplicate-number", 0, said, number)
                        }))
                        .children(listed),
                )
                .when(none, |picker| {
                    picker.child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr("No matching issues loaded.")),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::chosen;

    #[test]
    fn what_is_typed_for_a_duplicate_is_a_number_of_another_issue() {
        assert_eq!(chosen(" #12 ", 3), Ok(12));
        assert_eq!(
            chosen("", 3),
            Err("Enter an issue number in this repository.")
        );
        assert_eq!(chosen("x1", 3), Err("Use a whole issue number."));
        assert_eq!(chosen("0", 3), Err("Use a positive issue number."));
        assert_eq!(chosen("3", 3), Err("Choose a different issue."));
    }
}
