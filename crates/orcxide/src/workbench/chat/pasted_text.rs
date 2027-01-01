// A paste too long for the message box, kept as a "Pasted text" file and looked at over the chat, follows Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/shared/native-chat/input/composer/native-chat-long-paste.ts
//   src/shared/native-chat/attachments/native-chat-text-attachment-references.ts
//   src/renderer/src/components/native-chat/paste/use-native-chat-pasted-text-file.ts
//   src/renderer/src/components/native-chat/media/text/NativeChatTextAttachmentPreview.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Long pasted text.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use crate::i18n::tr;
use crate::workbench::Workbench;
use orcxide_core::{Message, quoted_reply};

use super::Chat;

/// A paste of this many bytes or more is attached as a file.
pub(in crate::workbench) const LONG_PASTE: usize = 32 * 1024;
/// A message that would grow past this takes its paste as a file, however short.
pub(in crate::workbench) const MESSAGE_LIMIT: usize = 256 * 1024;
/// More than this is not read to be shown.
const PREVIEW_LIMIT: u64 = 8 * 1024 * 1024;
/// A line is shown in rows of this many characters.
const COLUMNS: usize = 100;

const PREFIX: &str = "orcxide-paste-";

/// Whether the file is one that a paste was kept in.
pub(in crate::workbench) fn is_pasted_text(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending == "txt")
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(PREFIX))
}

/// The words of a sent message without the lines that name a pasted text, and the files those name.
pub(super) fn split(words: &str) -> (String, Vec<PathBuf>) {
    let mut kept = Vec::new();
    let mut pasted = Vec::new();
    for line in words.lines() {
        let named = line.trim();
        let named = named.strip_prefix('@').unwrap_or(named);
        let path = Path::new(named.trim_matches(['"', '\'']));
        if path.is_absolute() && is_pasted_text(path) {
            pasted.push(path.to_owned());
        } else {
            kept.push(line);
        }
    }
    (kept.join("\n").trim_end().to_owned(), pasted)
}

/// A pasted text that is looked at.
pub(in crate::workbench) struct Preview {
    path: PathBuf,
    /// The whole text, and the rows it is shown in; why it cannot be shown otherwise.
    read: Result<(SharedString, Rc<Vec<SharedString>>), &'static str>,
}

fn rows(text: &str) -> Vec<SharedString> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut rest = line;
        while let Some((cut, _)) = rest.char_indices().nth(COLUMNS) {
            rows.push(rest[..cut].to_owned().into());
            rest = &rest[cut..];
        }
        rows.push(rest.to_owned().into());
    }
    rows
}

fn read(path: &Path) -> Result<(SharedString, Rc<Vec<SharedString>>), &'static str> {
    const FAILED: &str = "This file can't be read.";
    let size = std::fs::metadata(path).map_err(|_| FAILED)?.len();
    if size > PREVIEW_LIMIT {
        return Err("This file is too large to preview.");
    }
    let text = std::fs::read_to_string(path).map_err(|_| FAILED)?;
    let shown = rows(&text);
    Ok((text.into(), Rc::new(shown)))
}

impl Workbench {
    /// Look at the text of a paste over the chat.
    pub(in crate::workbench) fn preview_pasted(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            let read = read(&path);
            chat.pasted = Some(Preview { path, read });
            cx.notify();
        }
    }

    pub(in crate::workbench) fn close_pasted(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.chat.as_mut().and_then(|chat| chat.pasted.take());
        if closed.is_some() {
            cx.notify();
        }
        closed.is_some()
    }

    /// Ask where to save the pasted text, and copy it there.
    fn save_pasted(path: PathBuf, window: &Window, cx: &Context<Self>) {
        let directory = std::env::home_dir().unwrap_or_default();
        let asked = cx.prompt_for_new_path(&directory, Some("pasted.txt"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = asked.await else {
                return;
            };
            let saved = cx
                .background_spawn(async move {
                    std::fs::copy(path, &target)
                        .map(drop)
                        .map_err(|error| format!("{}: {error}", target.display()))
                })
                .await;
            if let Err(error) = saved {
                let _ = this.update(cx, |this, cx| {
                    this.sidebar.report(error);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The card over the window that shows the pasted text.
    pub(in crate::workbench) fn pasted_view(&self, cx: &Context<Self>) -> Option<Div> {
        let preview = self.chat.as_ref()?.pasted.as_ref()?;
        let theme = cx.theme();
        let mut bar = div().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr("Pasted text")),
        );
        if let Ok((text, _)) = &preview.read {
            let path = preview.path.clone();
            bar = bar
                .child(
                    Clipboard::new("copy-pasted")
                        .value(text.clone())
                        .tooltip(tr("Copy"))
                        .xsmall(),
                )
                .child(
                    Button::new("save-pasted")
                        .ghost()
                        .xsmall()
                        .label(tr("Save"))
                        .on_click(cx.listener(move |_, _, window, cx| {
                            Self::save_pasted(path.clone(), window, cx);
                        })),
                );
        }
        let close = Button::new("close-pasted")
            .debug_selector(|| "close-pasted".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_pasted(cx);
            }));
        let body = match &preview.read {
            Ok((_, shown)) => {
                let shown = shown.clone();
                uniform_list("pasted-rows", shown.len(), move |range, _, _| {
                    range
                        .map(|at| div().whitespace_nowrap().child(shown[at].clone()))
                        .collect::<Vec<_>>()
                })
                .flex_1()
                .font_family(theme.mono_font_family.clone())
                .into_any_element()
            }
            Err(why) => div().child(tr(why)).into_any_element(),
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .py_4()
                .occlude()
                .bg(hsla(0., 0., 0., 0.4))
                .child(
                    div()
                        .debug_selector(|| "pasted-preview".to_owned())
                        .w(relative(0.8))
                        .h(relative(0.88))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_4()
                        .rounded_xl()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .text_color(theme.popover_foreground)
                        .text_sm()
                        .shadow_lg()
                        .child(bar.child(close))
                        .child(body),
                ),
        )
    }

    /// What stands of a message of `chat`: its words, and what goes above them. A long paste that went with it
    /// stands there as a card, not as the path of its file.
    pub(super) fn said_words<'a>(
        chat: &'a Chat,
        index: usize,
        message: &'a Message,
        cx: &Context<Self>,
    ) -> (Cow<'a, str>, Option<AnyElement>) {
        let quoted = message.from_user.then(|| quoted_reply(&message.text));
        let quoted = quoted.flatten();
        let said = quoted.as_ref().map_or(&*message.text, |quoted| quoted.rest);
        let (unpasted, pasted) = if message.from_user {
            split(said)
        } else {
            (String::new(), Vec::new())
        };
        let quoted = quoted.map(|quoted| Self::quoted_row(chat, index, &quoted, cx));
        if pasted.is_empty() {
            let linked = chat.linked.get(index).and_then(Option::as_deref);
            return (Cow::Borrowed(linked.unwrap_or(said)), quoted);
        }
        let above = div()
            .children(quoted)
            .child(Self::pasted_chips(index, pasted, cx));
        (Cow::Owned(unpasted), Some(above.into_any_element()))
    }

    /// The "Pasted text" chips of a sent message.
    fn pasted_chips(index: usize, pasted: Vec<PathBuf>, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(pasted.into_iter().enumerate().map(|(at, path)| {
                div()
                    .id(("sent-pasted", index * 100 + at))
                    .debug_selector(move || format!("sent-pasted-{index}-{at}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(cx.theme().muted)
                    .child(Icon::new(IconName::File).size_3())
                    .child(tr("Pasted text"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.preview_pasted(path.clone(), cx);
                    }))
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    #[test]
    fn the_lines_that_name_a_pasted_text_are_taken_out() {
        let (words, pasted) =
            super::split("look\n@/data/orcxide-paste-1-2-3.txt\n@/data/notes.txt");
        assert_eq!(words, "look\n@/data/notes.txt");
        assert_eq!(pasted, [PathBuf::from("/data/orcxide-paste-1-2-3.txt")]);
        assert_eq!(super::rows(&"a".repeat(250)).len(), 3);
    }
}
