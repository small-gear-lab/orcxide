//! Annotations in the browser view: a comment on an element, gathered into notes for the agent.
//!
//! The card, the notes and their wording follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/annotate/delivery/pending-browser-annotation-card.tsx`,
//! `annotate/browser-page-annotation-tray.tsx`, `annotate/grab/use-browser-page-grab-multi-selection.ts` and `annotate/browser-guest-grab-banner.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::dialog::button;
use super::{Id, Workbench};
use crate::design::{self, COMMENT, Intent, NOTES_PER_PAGE, Note, Picked};
use crate::i18n::{tr, trf};
use crate::launch::Launch;
use crate::status::Status;

/// The card of an annotation that is written or changed.
pub(super) struct Card {
    pub(super) picked: Picked,
    /// Those chosen together with it.
    pub(super) more: Vec<Picked>,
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
    /// The notes of a tab on their way to an agent that was started for them.
    sending: Option<(String, String)>,
}

/// What a note is headed with: its element, or how many it is about.
fn called(picked: &Picked, more: &[Picked]) -> String {
    if more.is_empty() {
        picked.label()
    } else {
        trf("{} selected elements", &[&(more.len() + 1).to_string()])
    }
}

impl Workbench {
    fn notes_shown(&self) -> &[Note] {
        let notes = self.browser.annotations.notes.get(&self.browser.shown);
        notes.map_or(&[], Vec::as_slice)
    }

    pub(super) fn toggle_annotating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_markup(window, cx);
        self.browser.annotations.on = !self.browser.annotations.on;
        self.focus_page(window, cx);
        self.browser.annotations.card = None;
        self.browser.picking = false;
        self.drop_grab(cx);
        self.leave_selection();
        self.redraw_layer(window, cx);
    }

    /// Ask for the one comment on all the chosen elements.
    pub(super) fn annotate_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = self.browser.selecting.selected.first().cloned() else {
            return;
        };
        let more = self.browser.selecting.selected[1..].to_vec();
        self.open_card(first, None, window, cx);
        if let Some(card) = &mut self.browser.annotations.card {
            card.more = more;
            self.browser.selecting.selected.clear();
            self.browser.said = None;
        }
        self.redraw_layer(window, cx);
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
            more: old.as_ref().map_or_else(Vec::new, |old| old.more.clone()),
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
            more: card.more,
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
        self.redraw_layer(window, cx);
        cx.notify();
    }

    fn drop_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.annotations.card = None;
        self.focus_page(window, cx);
        self.redraw_layer(window, cx);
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

    /// What is noted on the tab `page` of the browser and not sent yet, as its Copy button would give it; none
    /// when this window has no note there.
    pub(super) fn unsent_notes(&self, page: &str) -> Option<serde_json::Value> {
        let annotations = &self.browser.annotations;
        let notes = annotations.notes.get(page).filter(|n| !n.is_empty())?;
        let listed: Vec<serde_json::Value> = notes
            .iter()
            .map(|note| {
                serde_json::json!({
                    "comment": note.comment,
                    "intent": note.intent.word(),
                    "url": note.picked.page.sanitized_url,
                    "element": note.picked.label(),
                    "selector": note.picked.target.selector,
                    "images": note.images,
                })
            })
            .collect();
        let markdown = design::feedback(notes, annotations.details, page);
        Some(serde_json::json!({"annotations": listed, "markdown": markdown}))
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

    /// "Send notes to" an agent of this workspace; what it was told is no longer kept.
    pub(super) fn send_annotations(
        &mut self,
        tab: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.workspace().tabs.iter().position(|t| t.id == tab);
        let pane = found.and_then(|at| {
            let pane = self.panes.get(&self.workspace().tabs[at].active)?;
            let asks = pane.status == Some(Status::Waiting)
                || pane.status_file.as_deref().and_then(Status::read) == Some(Status::Waiting);
            Some((at, pane.view.clone(), asks))
        });
        let text = self.notes_text();
        if text.is_empty() {
            return;
        }
        let refused = match &pane {
            None => Some(tr("Terminal is no longer available")),
            // Enter would answer what the agent asks.
            Some((_, _, true)) => Some(tr("Agent needs permission")),
            Some((_, view, false)) => {
                (!view.read(cx).say(&self.reader(None), &format!("{text}\n")))
                    .then(|| tr("The agent cannot be given text without sending it right now"))
            }
        };
        if let Some(why) = refused {
            self.browser.said = Some(why.into());
            return cx.notify();
        }
        if let Some((at, ..)) = pane {
            self.browser.said = Some(tr("Notes sent.").into());
            self.forget_sent(&self.browser.shown.clone(), window, cx);
            self.show_tab(at, window, cx);
        }
    }

    /// Start a new agent on the notes. They are kept until it has them.
    fn send_annotations_to_new(
        &mut self,
        mut launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.notes_text();
        if text.is_empty() {
            return;
        }
        let tab = self.browser.shown.clone();
        let at_once = launch.prompt_is_argument(&text);
        if !at_once {
            self.browser.annotations.sending = Some((tab.clone(), text.clone()));
        }
        launch.prompt = Some(text);
        self.start_agent(launch, window, cx);
        if at_once {
            self.forget_sent(&tab, window, cx);
        }
    }

    /// A prompt was entered into an agent that was started for it.
    pub(super) fn prompt_entered(&mut self, prompt: &str, window: &Window, cx: &mut Context<Self>) {
        let sending = self
            .browser
            .annotations
            .sending
            .take_if(|(_, sent)| sent == prompt);
        if let Some((tab, _)) = sending {
            self.forget_sent(&tab, window, cx);
        }
    }

    fn forget_sent(&mut self, tab: &str, window: &Window, cx: &mut Context<Self>) {
        self.browser.annotations.notes.remove(tab);
        self.browser.annotations.on = false;
        self.leave_selection();
        self.redraw_layer(window, cx);
        cx.notify();
    }

    /// The agents of this workspace the notes can go to, and whether each asks something.
    pub(super) fn note_targets(&self) -> Vec<(Id, String, bool)> {
        let tabs = self.workspace().tabs.iter();
        let agents = tabs.filter_map(|tab| {
            tab.agent.as_ref()?;
            let name = tab
                .custom_title
                .as_ref()
                .or(tab.chat_name.as_ref())
                .or(tab.name.as_ref());
            let asks = self
                .panes
                .get(&tab.active)
                .is_some_and(|pane| pane.status == Some(Status::Waiting));
            Some((tab.id, name.cloned().unwrap_or_default(), asks))
        });
        agents.collect()
    }

    /// The menu of "Send to agent": the agents of the workspace, and those that can be started.
    fn send_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let targets = self.note_targets();
        let launches: Vec<Launch> = self
            .launches()
            .into_iter()
            .filter(|launch| launch.id.is_some() && launch.host.is_none())
            .collect();
        Button::new("notes-send")
            .label(tr("Send to agent"))
            .primary()
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.label(tr("Send notes to"));
                for (tab, name, asks) in targets.clone() {
                    let workbench = workbench.clone();
                    let said = if asks {
                        format!("{name} · {}", tr("Agent needs permission"))
                    } else {
                        name
                    };
                    menu = menu.item(PopupMenuItem::new(said).disabled(asks).on_click(
                        move |_, window, cx| {
                            // A window that is gone has no menu to press.
                            let _ = workbench.update(cx, |this, cx| {
                                this.send_annotations(tab, window, cx);
                            });
                        },
                    ));
                }
                menu = menu.separator().label(tr("New agent"));
                for launch in launches.clone() {
                    let workbench = workbench.clone();
                    menu = menu.item(PopupMenuItem::new(launch.name.clone()).on_click(
                        move |_, window, cx| {
                            let launch = launch.clone();
                            let _ = workbench.update(cx, |this, cx| {
                                this.send_annotations_to_new(launch, window, cx);
                            });
                        },
                    ));
                }
                menu
            })
    }

    pub(super) fn delete_note(&mut self, at: usize, window: &Window, cx: &mut Context<Self>) {
        let shown = &self.browser.shown;
        if let Some(notes) = self.browser.annotations.notes.get_mut(shown)
            && at < notes.len()
        {
            notes.remove(at);
            self.redraw_layer(window, cx);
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
        let title = div().truncate().child(called(&card.picked, &card.more));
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
        // The pasted pictures as they look, each with what takes it out again.
        let images = card.images.iter().enumerate().map(|(at, image)| {
            div()
                .flex()
                .items_start()
                .child(img(image.clone()).h(px(56.)).max_w(px(120.)))
                .child(
                    button(("card-image-remove", at), "×", false, cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(card) = &mut this.browser.annotations.card
                                && at < card.images.len()
                            {
                                card.images.remove(at);
                                cx.notify();
                            }
                        },
                    )),
                )
        });
        let images = (!card.images.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(images)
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
                        .child(div().truncate().child(called(&note.picked, &note.more)))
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
                    button(("note-delete", at), tr("Delete"), false, cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.delete_note(at, window, cx);
                        },
                    )),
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
                        |this, _, window, cx| {
                            this.browser.annotations.notes.remove(&this.browser.shown);
                            this.browser.annotations.clearing = false;
                            this.redraw_layer(window, cx);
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
            .child(self.send_menu(cx))
    }
}
