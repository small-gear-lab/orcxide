// What is shown instead of a diff that is too large follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/editor/diff/large-files/LargeDiffFallback.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is said of a diff that is too large to be drawn.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{LargeDiff, MAX_DIFF_CHARACTERS, MAX_DIFF_LINES};

use crate::i18n::{tr, trf};

/// A count with its thousands set apart.
fn counted(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub(in crate::workbench) fn fallback(path: &str, size: LargeDiff, cx: &App) -> AnyElement {
    let reason = if size.by_lines() {
        tr("line count exceeds the safe display limit")
    } else {
        tr("character count exceeds the safe display limit")
    };
    let said = |label: &'static str, value: String| div().child(format!("{}: {value}", tr(label)));
    div()
        .debug_selector(|| "large-diff".to_owned())
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .px_4()
        .py_6()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().foreground)
                .child(tr("This diff is too large to display safely.")),
        )
        .child(path.to_owned())
        .child(said("Original lines", counted(size.original)))
        .child(said("Modified lines", counted(size.modified)))
        .child(said("Characters", counted(size.characters)))
        .child(said("Reason", reason.to_owned()))
        .child(trf(
            "Limits: {} lines per side · {} combined characters",
            &[&counted(MAX_DIFF_LINES), &counted(MAX_DIFF_CHARACTERS)],
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::counted;

    #[test]
    fn thousands_are_set_apart() {
        assert_eq!(counted(0), "0");
        assert_eq!(counted(999), "999");
        assert_eq!(counted(1_200_000), "1,200,000");
    }
}
