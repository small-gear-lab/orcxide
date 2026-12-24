//! Annotations in the browser view: a comment on an element, gathered into notes for the agent.
//!
//! The card, the notes and their wording follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/annotate/delivery/pending-browser-annotation-card.tsx`,
//! `annotate/browser-page-annotation-tray.tsx` and `annotate/browser-guest-grab-banner.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use crate::design::{self, COMMENT, Intent, NOTES_PER_PAGE, Note, Picked};
use crate::i18n::{tr, trf};

/// The card of an annotation that is written or changed.
pub(super) struct Card {
    pub(super) picked: Picked,
    pub(super) intent: Intent,
    pub(super) images: Vec<PathBuf>,
    /// The note that is changed; none for a new one.
    pub(super) at: Option<usize>,
    pub(super) comment: Entity<TextareaState>,
    _events: Subscription,
}

#[derive(Default)]
pub(super) struct Annotations {
    pub(super) on: bool,
    pub(super) card: Option<Card>,
    /// The notes of each tab of the browser.
    pub(super) notes: HashMap<String, Vec<Note>>,
    details: bool,
    /// Whether clearing the notes is asked about.
    clearing: bool,
}

impl Workbench {
    fn notes_shown(&self) -> &[Note] {
        let notes = self.browser.annotations.notes.get(&self.browser.shown);
        notes.map_or(&[], Vec::as_slice)
    }

    pub(super) fn toggle_annotating(&mut self, cx: &mut Context<Self>) {
        self.browser.annotations.on = !self.browser.annotations.on;
        self.browser.annotations.card = None;
        self.browser.picking = false;
        self.drop_grab(cx);
    }

    /// Ask for the comment on an element of the page.
    pub(super) fn open_card(
        &mut self,
        picked: Picked,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if at.is_none() && self.notes_shown().len() >= NOTES_PER_PAGE {
            let limit = NOTES_PER_PAGE.to_string();
            self.browser.said = Some(
                trf(
                    "Limit of {} annotations reached. Send, delete or clear some to add more.",
                    &[&limit],
                )
                .into(),
            );
            return cx.notify();
        }
        let old = at.and_then(|at| self.notes_shown().get(at).cloned());
        let comment = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder(tr("Describe what the agent should change here..."))
        });
        if let Some(old) = &old {
            comment.update(cx, |input, cx| {
                input.set_value(old.comment.clone(), window, cx);
            });
        }
        let events = cx.subscribe_in(&comment, window, |this, _, event, window, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) {
                this.keep_annotation(window, cx);
            }
        });
        comment.update(cx, |input, cx| input.focus(window, cx));
        self.browser.annotations.card = Some(Card {
            picked,
            intent: old.as_ref().map_or_default(|old| old.intent),
            images: old.map_or_default(|old| old.images),
            at,
            comment,
            _events: events,
        });
        cx.notify();
    }

    /// Add the note of the card, or keep what was changed. A card without a comment stays.
    pub(super) fn keep_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = &self.browser.annotations.card else {
            return;
        };
        let comment = card.comment.read(cx).value();
        let comment: String = comment.trim().chars().take(COMMENT).collect();
        if comment.is_empty() {
            return;
        }
        let Some(card) = self.browser.annotations.card.take() else {
            return;
        };
        let note = Note {
            picked: card.picked,
            comment,
            intent: card.intent,
            images: card.images,
        };
        let shown = self.browser.shown.clone();
        let notes = self.browser.annotations.notes.entry(shown).or_default();
        match card.at.and_then(|at| notes.get_mut(at)) {
            Some(old) => *old = note,
            None => notes.push(note),
        }
        self.focus_page(window, cx);
        cx.notify();
    }

    fn drop_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.annotations.card = None;
        self.focus_page(window, cx);
        cx.notify();
    }

    /// Keep the pictures of the clipboard for the note; false when it holds none, so that its text is pasted.
    pub(super) fn paste_into_card(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let pictures: Vec<Vec<u8>> = item
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image.bytes.clone()),
                _ => None,
            })
            .collect();
        let kept: Vec<PathBuf> = pictures
            .iter()
            .filter_map(|bytes| self.keep_picture(bytes))
            .collect();
        let Some(card) = &mut self.browser.annotations.card else {
            return false;
        };
        card.images.extend(kept);
        cx.notify();
        !pictures.is_empty()
    }

    fn notes_text(&self) -> String {
        let annotations = &self.browser.annotations;
        design::feedback(self.notes_shown(), annotations.details, &self.browser.shown)
    }

    pub(super) fn copy_annotations(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.notes_text()));
        self.browser.said = Some(tr("Copied").into());
        cx.notify();
    }

    /// The notes to the agent; what it was told is no longer kept.
    fn send_annotations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.notes_text();
        if self.tell_agent(&format!("{text}\n"), window, cx) {
            self.browser.annotations.notes.remove(&self.browser.shown);
            self.browser.annotations.on = false;
        }
    }

    pub(super) fn delete_note(&mut self, at: usize, cx: &mut Context<Self>) {
        let shown = &self.browser.shown;
        if let Some(notes) = self.browser.annotations.notes.get_mut(shown)
            && at < notes.len()
        {
            notes.remove(at);
            cx.notify();
        }
    }

    /// Over the page: the card while one is written, else the notes.
    pub(super) fn annotations_over_page(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let annotations = &self.browser.annotations;
        let panel = div()
            .id("annotations")
            .debug_selector(|| "annotations".to_owned())
            .occlude()
            .absolute()
            .bottom_2()
            .right_2()
            .w(px(380.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover);
        if let Some(card) = &annotations.card {
            return Some(panel.children(Self::card_rows(card, cx)));
        }
        if !annotations.on && self.notes_shown().is_empty() {
            return None;
        }
        Some(panel.children(self.annotation_rows(cx)))
    }

    fn card_rows(card: &Card, cx: &Context<Self>) -> Vec<AnyElement> {
        let intent = |name: &'static str, value: Intent| {
            button(name, tr(name), card.intent == value, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(card) = &mut this.browser.annotations.card {
                        card.intent = value;
                        cx.notify();
                    }
                },
            ))
        };
        let entity = cx.entity().downgrade();
        let name = if card.at.is_some() { "Save" } else { "Add" };
        let title = div().truncate().child(card.picked.label());
        let comment = div()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.drop_card(window, cx);
                }
            }))
            .child(Textarea::new(&card.comment).on_paste(move |item, _, cx| {
                entity
                    .update(cx, |this, cx| this.paste_into_card(item, cx))
                    .unwrap_or(false)
            }));
        let images = card.images.iter().map(|image| {
            let name = image.file_name().unwrap_or_default().to_string_lossy();
            div()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(name.into_owned())
                .into_any_element()
        });
        let choices = div()
            .flex()
            .gap_2()
            .child(intent("Change", Intent::Change))
            .child(intent("Question", Intent::Question));
        let actions = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("card-cancel", tr("Cancel"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.drop_card(window, cx))),
            )
            .child(
                button("card-add", tr(name), true, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.keep_annotation(window, cx))),
            );
        [title, comment]
            .into_iter()
            .map(IntoElement::into_any_element)
            .chain(images)
            .chain([choices, actions].map(IntoElement::into_any_element))
            .collect()
    }

    fn annotation_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let notes = self.notes_shown();
        let count = notes.len().to_string();
        let hint = if notes.is_empty() {
            tr("Click an element to add feedback for the agent.").to_owned()
        } else {
            trf(
                "Annotations ready: {}. Select another element or copy all feedback.",
                &[&count],
            )
        };
        let mut rows = vec![
            div().child(tr("Notes")).into_any_element(),
            div()
                .text_color(cx.theme().muted_foreground)
                .child(hint)
                .into_any_element(),
        ];
        if notes.is_empty() {
            return rows;
        }
        let list = notes.iter().enumerate().map(|(at, note)| {
            let picked = note.picked.clone();
            div()
                .flex()
                .gap_2()
                .child(format!("{}.", at + 1))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(note.picked.label()))
                        .child(div().child(note.comment.clone())),
                )
                .child(
                    button(("note-edit", at), tr("Edit"), false, cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.open_card(picked.clone(), Some(at), window, cx);
                        },
                    )),
                )
                .child(
                    button(("note-delete", at), tr("Delete"), false, cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.delete_note(at, cx))),
                )
        });
        rows.push(
            div()
                .id("note-list")
                .flex()
                .flex_col()
                .gap_1()
                .max_h(px(200.))
                .overflow_y_scroll()
                .children(list)
                .into_any_element(),
        );
        rows.push(
            Checkbox::new("note-details")
                .label(tr("Include page details"))
                .checked(self.browser.annotations.details)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    this.browser.annotations.details = *checked;
                    cx.notify();
                }))
                .into_any_element(),
        );
        rows.push(self.note_actions(&count, cx).into_any_element());
        rows
    }

    fn note_actions(&self, count: &str, cx: &Context<Self>) -> Div {
        let row = div().flex().flex_wrap().justify_end().gap_2();
        let clearing = |on: bool| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.browser.annotations.clearing = on;
                cx.notify();
            })
        };
        if self.browser.annotations.clearing {
            return row
                .child(div().child(trf("Clear {} notes from this page?", &[count])))
                .child(button("notes-keep", tr("Cancel"), false, cx).on_click(clearing(false)))
                .child(
                    button("notes-clear-yes", tr("Clear notes"), true, cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.browser.annotations.notes.remove(&this.browser.shown);
                            this.browser.annotations.clearing = false;
                            cx.notify();
                        },
                    )),
                );
        }
        row.child(button("notes-clear", tr("Clear notes"), false, cx).on_click(clearing(true)))
            .child(
                button("notes-copy", tr("Copy"), false, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.copy_annotations(cx))),
            )
            .child(
                button("notes-send", tr("Send to agent"), true, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.send_annotations(window, cx))),
            )
    }
}
