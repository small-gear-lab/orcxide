// The card over a row of the items and the keys that answer an open one follow Orca
// (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/bots/items/list/BotItemHoverCard.tsx
//   src/renderer/src/components/bots/items/questions/bot-item-quick-reply-nav.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The card over a row of the items, in which what is asked can be answered, and the keys that answer an open item:
//! a digit picks the option of that number, and Ctrl with the arrows walks the options and the comment box.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Item, ItemAnswer, ItemStatus};

use super::Workbench;
use super::dialog::button;
use crate::i18n::tr;

/// The options of the first question of `item` that waits, when one of them answers it.
fn quick_replies(item: &Item) -> Option<(usize, Vec<String>)> {
    let (at, question) = item.asked().next()?;
    if question.multi || question.options.is_empty() {
        return None;
    }
    let labels = question.options.iter().map(|option| option.label.clone());
    Some((at, labels.collect()))
}

/// Where the mark goes from `marked` among `stops`, one on for a step of 1 and one back for -1.
const fn stepped(marked: Option<usize>, stops: usize, step: isize) -> usize {
    match marked {
        None if step > 0 => 0,
        None => stops - 1,
        Some(at) => (at.cast_signed() + step)
            .rem_euclid(stops.cast_signed())
            .cast_unsigned(),
    }
}

impl Workbench {
    /// `row` of the items, with the card that shows over it.
    pub(super) fn item_hover_card(
        item: &Item,
        row: impl IntoElement + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let number = item.number;
        let shown = item.clone();
        let workbench = cx.weak_entity();
        HoverCard::new(("item-card", number))
            .trigger_style(StyleRefinement::default().w_full().flex_none())
            .trigger(row)
            .content(move |_, _, cx| Self::item_hover_content(&shown, &workbench, cx))
            .into_any_element()
    }

    /// The title, and under it what is asked, what is waited for, or what it is about.
    fn item_hover_content(item: &Item, workbench: &WeakEntity<Self>, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let number = item.number;
        let card = div()
            .debug_selector(move || format!("item-card-{number}"))
            .flex()
            .flex_col()
            .gap_1()
            .w(px(280.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(item.title.clone()),
            );
        let said = |text: String| div().text_xs().text_color(muted).line_clamp(3).child(text);
        let asked = item.asked().next();
        if let Some((at, question)) = asked {
            let steps = item.questions.len();
            let step = (steps > 1).then(|| format!("{}/{steps}", at + 1));
            let prompt = div()
                .flex()
                .justify_between()
                .items_start()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(question.prompt.clone())
                .children(step);
            // Several may be picked, or words are asked for: that is done in the item.
            if question.multi || question.options.is_empty() {
                let workbench = workbench.clone();
                return card.child(
                    prompt
                        .id(("item-card-open", number))
                        .cursor_pointer()
                        .on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.toggle_item(number, window, cx);
                            });
                        }),
                );
            }
            let options = question.options.iter().enumerate().map(|(n, option)| {
                let label = option.label.clone();
                let words = if question.recommended == Some(n) {
                    format!("{label} · {}", tr("Recommended"))
                } else {
                    label.clone()
                };
                let workbench = workbench.clone();
                button(
                    SharedString::from(format!("card-reply-{number}-{n}")),
                    words,
                    false,
                    cx,
                )
                .debug_selector(move || format!("card-reply-{number}-{n}"))
                .on_click(move |_, window, cx| {
                    let answer = ItemAnswer::Pick(at, label.clone());
                    let _ = workbench.update(cx, |this, cx| {
                        this.answer_item(number, answer, window, cx);
                    });
                })
            });
            return card.child(prompt).children(options);
        }
        if item.status == ItemStatus::Waiting && !item.wait.is_empty() {
            return card.child(said(item.wait.clone()));
        }
        card.when(!item.description.is_empty(), |card| {
            card.child(said(item.description.clone()))
        })
    }

    /// The keys of an open item that answer it.
    pub(super) fn item_answer_keys(view: Div, number: u64, cx: &Context<Self>) -> Div {
        view.capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if this.answer_by_key(number, &event.keystroke, window, cx) {
                cx.stop_propagation();
            }
        }))
    }

    /// Do what `key` means for what the item `number` asks; false when it is not one of its keys.
    fn answer_by_key(
        &mut self,
        number: u64,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let held = key.modifiers;
        let Some((_, page)) = self.page_here() else {
            return false;
        };
        let (item_focus, input, marked) = (
            page.item_focus.clone(),
            page.item_input.clone(),
            page.marked,
        );
        let in_box = input.read(cx).focus_handle(cx).is_focused(window);
        // A field of the item other than the comment box keeps its keys.
        let on_item = item_focus.is_focused(window);
        if !(on_item || in_box && input.read(cx).value().is_empty()) {
            return false;
        }
        let item = self.bots.items.iter().find(|item| item.number == number);
        let Some((at, labels)) = item.and_then(quick_replies) else {
            return false;
        };
        let mod_only = held.secondary(cx) && !held.shift && !held.alt;
        let step = match key.key.as_str() {
            "up" if mod_only => Some(-1),
            "down" if mod_only => Some(1),
            _ => None,
        };
        if let Some(step) = step {
            // The comment box is the last stop.
            let from = if in_box { Some(labels.len()) } else { marked };
            let to = stepped(from, labels.len() + 1, step);
            if to == labels.len() {
                input.update(cx, |input, cx| input.focus(window, cx));
            } else {
                item_focus.focus(window, cx);
            }
            if let Some(page) = self.page_mut() {
                page.marked = Some(to);
            }
            cx.notify();
            return true;
        }
        if in_box || held.modified() || held.shift {
            return false;
        }
        let picked = if key.key == "enter" {
            marked
        } else {
            let digit = key
                .key
                .parse::<usize>()
                .ok()
                .filter(|d| (1..=9).contains(d));
            digit.map(|digit| digit - 1)
        };
        let Some(picked) = picked else {
            return false;
        };
        if let Some(label) = labels.get(picked) {
            self.answer_item(number, ItemAnswer::Pick(at, label.clone()), window, cx);
        } else if picked == labels.len() {
            input.update(cx, |input, cx| input.focus(window, cx));
        } else {
            return false;
        }
        if let Some(page) = self.page_mut() {
            page.marked = None;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::stepped;

    #[test]
    fn the_mark_goes_round_the_options_and_the_box() {
        assert_eq!(stepped(None, 3, 1), 0);
        assert_eq!(stepped(None, 3, -1), 2);
        assert_eq!(stepped(Some(2), 3, 1), 0);
        assert_eq!(stepped(Some(0), 3, -1), 2);
    }
}
