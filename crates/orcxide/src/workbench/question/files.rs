// The files of an answer are taken and told to the agent as Orca (https://github.com/stablyai/orca) does, at commit
// ff0a65441080:
//   src/renderer/src/components/native-chat/prompts/use-native-chat-question-attachments.ts
//   src/renderer/src/components/native-chat/prompts/NativeChatQuestionAttachments.tsx
//   src/shared/agent-session/requests/prompts/agent-session-question-answer.ts
//   src/shared/native-chat/input/questions/native-chat-question-option-label.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files of an answer to a question of a structured chat: no agent takes a file as an answer, so each path goes
//! with the words of the user.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Answer, Question, pasted_path};

use super::Asked;
use crate::i18n::{tr, trf};
use crate::structured::Answered;
use crate::workbench::Workbench;
use crate::workbench::composer::converted_pictures;

/// An answer takes up to this many files.
const MOST: usize = 10;

/// Whether the agent reads the picture at `path` where it stands.
fn inline_image(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["png", "jpg", "jpeg", "gif", "webp"]
            .iter()
            .any(|image| extension.eq_ignore_ascii_case(image))
    })
}

/// The label of a choice without the mark of the one that the agent suggests.
fn shown(label: &str) -> &str {
    let trimmed = label.trim_end();
    let start = trimmed.len().checked_sub("(recommended)".len());
    let marked = start.filter(|&start| {
        trimmed
            .get(start..)
            .is_some_and(|end| end.eq_ignore_ascii_case("(recommended)"))
    });
    match marked.map(|start| trimmed[..start].trim_end()) {
        Some(before) if !before.is_empty() => before,
        _ => label,
    }
}

/// What the client is told of one question: with files, their paths follow the words of the user, after the choice
/// where only one can be made.
pub(super) fn answered(question: &Question, answer: &Answer, files: &[PathBuf]) -> Answered {
    let mut told = Answered {
        chosen: answer.chosen.clone(),
        other: answer.other.clone(),
    };
    if files.is_empty() {
        return told;
    }
    let mut words = Vec::new();
    if !question.several {
        // Words of the user replace the choice, as they do without files.
        if told.other.trim().is_empty() {
            let choices = told.chosen.iter();
            words.extend(
                choices.filter_map(|&at| Some(shown(&question.choices.get(at)?.0).to_owned())),
            );
        }
        told.chosen.clear();
    }
    if !told.other.trim().is_empty() {
        words.push(told.other);
    }
    let lines = files.iter().map(|path| {
        let kind = if inline_image(path) { "image" } else { "file" };
        let quoted = serde_json::to_string(&path.to_string_lossy()).unwrap_or_default();
        format!("Attached {kind}: {quoted}")
    });
    words.push(lines.collect::<Vec<_>>().join("\n"));
    told.other = words.join("\n\n");
    told
}

impl Workbench {
    fn asked_of(&mut self, pane: super::super::Id) -> Option<&mut Asked> {
        let chats = self.chat.iter_mut().chain(&mut self.care.beside);
        let chat = chats.into_iter().find(|chat| chat.pane == pane)?;
        chat.asked.as_mut()
    }

    /// Put these files with the answer to the question `at`.
    pub(in crate::workbench) fn add_answer_files(
        &mut self,
        at: usize,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let pane = chat.pane;
        let Some(asked) = chat.asked.as_mut().filter(|a| a.takes_files && !a.sent) else {
            return;
        };
        if asked.folded {
            self.sidebar
                .report(tr("Open the question to attach files to its answer.").to_owned());
            cx.notify();
            return;
        }
        let (converted, plain): (Vec<PathBuf>, Vec<PathBuf>) = paths
            .into_iter()
            .partition(|path| crate::pictures::convert::convertible(path));
        if !converted.is_empty() {
            asked.converting += 1;
            let questions = asked.questions.clone();
            let converting = cx.background_spawn(async move { converted_pictures(converted) });
            cx.spawn(async move |this, cx| {
                let converted = converting.await;
                let _ = this.update(cx, |this, cx| {
                    // Another question may stand there now.
                    let same = |asked: &&mut Asked| asked.questions == questions;
                    let Some(asked) = this.asked_of(pane).filter(same) else {
                        return;
                    };
                    asked.converting = asked.converting.saturating_sub(1);
                    let paths = this.keep_converted(converted, cx);
                    this.with_chat(pane, |this| this.put_answer_files(at, paths, cx));
                });
            })
            .detach();
        }
        self.put_answer_files(at, plain, cx);
    }

    fn put_answer_files(&mut self, at: usize, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if pasted_path(&path).is_none() {
                self.sidebar.report(trf(
                    "{} cannot be attached",
                    &[&format!("{:?}", path.display().to_string())],
                ));
                continue;
            }
            let Some(asked) = self.chat.as_mut().and_then(|chat| chat.asked.as_mut()) else {
                return;
            };
            let Some(files) = asked.files.get_mut(at) else {
                return;
            };
            if files.contains(&path) {
                continue;
            }
            if files.len() >= MOST {
                self.sidebar
                    .report(trf("An answer takes up to {} files.", &[&MOST.to_string()]));
                break;
            }
            files.push(path);
        }
        cx.notify();
    }

    /// Ask the desktop for files of the answer to the question `at`.
    pub(super) fn browse_answer_files(&self, at: usize, window: &Window, cx: &Context<Self>) {
        let Some(pane) = self.chat.as_ref().map(|chat| chat.pane) else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr("Attach").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    this.with_chat(pane, |this| this.add_answer_files(at, paths, cx));
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    this.sidebar.report(error.to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Put the files and the picture of the clipboard with the answer; false when its text is to be pasted.
    pub(super) fn paste_into_answer(
        &mut self,
        at: usize,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> bool {
        let entries = item.entries();
        let copied = entries
            .iter()
            .any(|entry| matches!(entry, ClipboardEntry::ExternalPaths(_)));
        if !copied && item.text().is_some_and(|text| !text.is_empty()) {
            return false;
        }
        let paths = self.clipboard_files(item, cx);
        if paths.is_empty() {
            return false;
        }
        self.add_answer_files(at, paths, cx);
        true
    }

    /// The files of the answer to the question `at`: pictures as they look, the others by name.
    pub(super) fn answer_files_view(asked: &Asked, at: usize, cx: &Context<Self>) -> Div {
        let files = asked.files[at].iter().enumerate().map(|(place, path)| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.to_string_lossy().into_owned();
            let drawn = if inline_image(path) {
                img(path.clone()).h_12().max_w_24().into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Icon::new(IconName::File).size_3())
                    .child(name)
                    .into_any_element()
            };
            div()
                .debug_selector(move || format!("answer-file-{at}-{place}"))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(drawn)
                .child(
                    Button::new(("remove-answer-file", at * 100 + place))
                        .debug_selector(move || format!("remove-answer-file-{at}-{place}"))
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .tooltip(tr("Remove attachment"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let asked = this.chat.as_mut().and_then(|chat| chat.asked.as_mut());
                            if let Some(files) = asked.and_then(|asked| asked.files.get_mut(at))
                                && place < files.len()
                            {
                                files.remove(place);
                                cx.notify();
                            }
                        })),
                )
        });
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .when(asked.converting > 0, |all| {
                all.child(div().opacity(0.6).child(tr("Converting to JPEG…")))
            })
            .children(files)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use orcxide_core::{Answer, questions_of};

    use super::{answered, shown};

    #[test]
    fn the_paths_follow_the_words_of_an_answer() {
        let asks = serde_json::json!({"questions": [
            {"question": "Which?", "options": [{"label": "Tabs (Recommended)"}, {"label": "Spaces"}]},
            {"question": "Also?", "multiSelect": true, "options": [{"label": "A"}]},
        ]});
        let questions = questions_of(&asks);
        let files = [PathBuf::from("/x/a b.PNG"), PathBuf::from("/x/c.txt")];
        let lines = "Attached image: \"/x/a b.PNG\"\nAttached file: \"/x/c.txt\"";
        let picked = Answer {
            chosen: vec![0],
            other: String::new(),
        };
        let told = answered(&questions[0], &picked, &files);
        assert_eq!(told.chosen, Vec::<usize>::new());
        assert_eq!(told.other, format!("Tabs\n\n{lines}"));
        let typed = Answer {
            chosen: vec![0],
            other: "  indented".to_owned(),
        };
        let told = answered(&questions[0], &typed, &files);
        assert_eq!(told.other, format!("  indented\n\n{lines}"));
        let told = answered(&questions[1], &picked, &files);
        assert_eq!((told.chosen, told.other), (vec![0], lines.to_owned()));
        let told = answered(&questions[1], &picked, &[]);
        assert_eq!((told.chosen, told.other), (vec![0], String::new()));
        assert_eq!(shown("(recommended)"), "(recommended)");
        assert_eq!(shown("é (RECOMMENDED) "), "é");
    }
}
