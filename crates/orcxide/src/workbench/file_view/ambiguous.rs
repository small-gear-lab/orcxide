// Which characters are boxed follows the Unicode highlighter of monaco-editor 0.55.1, the editor of Orca
// (https://github.com/microsoft/monaco-editor,
// `esm/vs/editor/common/services/unicodeTextModelHighlighter.js` and `esm/vs/base/common/strings.js`).
// Copyright (c) 2016 - present Microsoft Corporation. MIT License: see licenses/monaco-editor-MIT.txt.
//! Characters that look like common ASCII ones, such as the Turkish dotless i.

mod confusables;

use std::ops::Range;
use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, RangeDecoration, RangeDecorationStyle};
use gpui_kit::{Context, Entity};

use super::Preview;
use crate::workbench::Workbench;

/// No more than these are boxed in one file.
const MOST: usize = 1000;

/// The lists of the locales that the person reads: that of the window and that of the system.
pub(super) fn lists(locales: &[&str]) -> Vec<&'static [u32]> {
    let mut lists: Vec<&[u32]> = locales
        .iter()
        .filter_map(|locale| {
            // As `zh_Hant_TW.UTF-8` or `pt_BR`.
            let locale = locale.split(['.', '@']).next()?.replace('_', "-");
            let lower = locale.to_ascii_lowercase();
            let name = match lower.split('-').next()? {
                "zh" if lower.contains("hant")
                    || lower.ends_with("-tw")
                    || lower.ends_with("-hk") =>
                {
                    "zh-hant"
                }
                "zh" => "zh-hans",
                "pt" => "pt-BR",
                language => language,
            };
            confusables::LOCALES
                .iter()
                .find(|(of, _)| *of == name)
                .map(|(_, list)| *list)
        })
        .collect();
    if lists.is_empty() {
        lists.push(confusables::DEFAULT);
    }
    lists
}

/// Whether `c` looks like an ASCII character to someone who reads all of those locales.
fn confusable(c: char, lists: &[&[u32]]) -> bool {
    let c = u32::from(c);
    confusables::COMMON.binary_search(&c).is_ok()
        || lists.iter().all(|list| list.binary_search(&c).is_ok())
}

fn parts_words(c: char) -> bool {
    c.is_whitespace() || "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?".contains(c)
}

/// The bytes of `text` that hold characters to box.
///
/// A word without ASCII that has a letter which looks like nothing else is a word of its language, and is not boxed.
pub(super) fn boxes(text: &str, lists: &[&[u32]]) -> Vec<Range<usize>> {
    let mut boxes = Vec::new();
    if text.is_ascii() {
        return boxes;
    }
    let mut start = 0;
    for piece in text.split_inclusive(parts_words) {
        let word = piece.strip_suffix(parts_words).unwrap_or(piece);
        let of_its_language =
            !word.chars().any(|c| c.is_ascii()) && word.chars().any(|c| !confusable(c, lists));
        for (at, c) in piece.char_indices() {
            if c.is_ascii() || (at < word.len() && of_its_language) || !confusable(c, lists) {
                continue;
            }
            if boxes.len() == MOST {
                return boxes;
            }
            boxes.push(start + at..start + at + c.len_utf8());
        }
        start += piece.len();
    }
    boxes
}

/// The locale of the system, as `LC_ALL`, `LC_CTYPE` and `LANG` say it, in that order.
fn of_system() -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default()
}

/// Keep the characters of `editor` boxed as long as it lives, while the setting is on. Markdown is never boxed.
pub(super) fn follow(path: &Path, editor: &Entity<EditorState>, cx: &mut Context<Workbench>) {
    if Preview::of(path) == Some(Preview::Markdown) {
        return;
    }
    let marks = editor.update(cx, |editor, cx| {
        editor.create_range_decorations_collection(Vec::new(), cx)
    });
    let system = of_system();
    let mut seen = None;
    let mut refresh =
        move |this: &Workbench, editor: Entity<EditorState>, cx: &mut Context<Workbench>| {
            let on = this.editing.config.highlight_ambiguous_characters;
            let language = crate::i18n::language_code();
            if super::is_large(editor.read(cx).text().len()) {
                // Setting marks tells the editor, which tells this again: only what was boxed is taken away.
                if seen.take().is_some() {
                    marks.set(Vec::new(), cx);
                }
                return;
            }
            let text = editor.read(cx).value();
            let now = (on, language, text);
            if seen.as_ref() == Some(&now) {
                return;
            }
            let found = if on {
                boxes(&now.2, &lists(&[language, &system]))
            } else {
                Vec::new()
            };
            let color = cx.theme().warning;
            let found = found
                .into_iter()
                .map(|range| {
                    RangeDecoration::new(range)
                        .with_style(RangeDecorationStyle::Frame)
                        .with_color(color)
                })
                .collect();
            marks.set(found, cx);
            seen = Some(now);
        };
    cx.observe(editor, move |this, editor, cx| refresh(this, editor, cx))
        .detach();
    // What it holds at the start is looked at too.
    editor.update(cx, |_, cx| cx.notify());
}

#[cfg(test)]
mod tests {
    use super::{boxes, lists};

    fn boxed(text: &str, locale: &str) -> Vec<String> {
        boxes(text, &lists(&[locale]))
            .into_iter()
            .map(|range| text[range].to_owned())
            .collect()
    }

    #[test]
    fn what_passes_for_ascii_is_boxed() {
        assert_eq!(boxed("let var\u{131}able = 1;", "en_US.UTF-8"), ["\u{131}"]);
        // A Cyrillic а in an English word.
        assert_eq!(boxed("p\u{430}ypal.com", "en"), ["\u{430}"]);
        // A Greek question mark ends the line.
        assert_eq!(boxed("x = 1\u{37e}", "en"), ["\u{37e}"]);
        assert_eq!(boxed("plain text", "en"), Vec::<String>::new());
    }

    #[test]
    fn words_of_a_language_are_not_boxed() {
        assert_eq!(boxed("привет мир", "en"), Vec::<String>::new());
        assert_eq!(
            boxed("日本語の文章（テスト）です。", "ja_JP.UTF-8"),
            Vec::<String>::new()
        );
    }
}
