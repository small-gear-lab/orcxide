// The rail of the prompts, its sampling, its previews and its filter follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/viewport/rail/NativeChatMessageRail.tsx
//   src/renderer/src/components/native-chat/viewport/rail/NativeChatRailPreview.tsx
//   src/renderer/src/components/native-chat/viewport/rail/NativeChatRailSearch.tsx
//   src/renderer/src/components/native-chat/viewport/rail/native-chat-message-rail-items.ts
//   src/renderer/src/components/native-chat/viewport/rail/native-chat-active-rail-item.ts
//   src/shared/agent-session/view/messages/agent-session-conversation-outline.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rail beside the chat: a mark for each thing the user said, to see what it was and to go back to it.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::Message;

use super::{Chat, place, runs};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use orcxide_core::quoted_reply;

/// The rail never draws more marks than this; a longer conversation is sampled.
const MOST_TICKS: usize = 20;
const FEWEST_TICKS: usize = 3;
/// The height of one mark.
const PITCH: f32 = 11.;
/// The share of the height of the chat that the marks may take.
const SHARE: f32 = 0.7;
/// Below this width its preview would cover what is read.
const NARROWEST: Pixels = px(512.);
/// How much of a prompt or a reply a preview holds.
const PREVIEW: usize = 200;
/// How many results of the filter are shown around the chosen one.
const RESULTS: usize = 12;

#[derive(Default)]
pub(super) struct Rail {
    /// The message whose mark is under the pointer.
    hovered: Option<usize>,
    /// The message that was gone to, lit until the reader moves.
    pub(super) picked: Option<usize>,
    search: Option<Search>,
    /// Where the conversation was drawn: the rail needs room, and what floats over it needs to know where it is.
    room: Rc<Cell<Bounds<Pixels>>>,
}

struct Search {
    input: Entity<InputState>,
    /// Which of the results is chosen.
    chosen: usize,
    _events: Subscription,
}

/// The messages that a person wrote, in their order.
fn prompts(messages: &[Message]) -> Vec<usize> {
    (0..messages.len())
        .filter(|&at| messages[at].said() && messages[at].from_user)
        .collect()
}

/// The words on one line, cut to what a preview holds.
fn line(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match joined.char_indices().nth(PREVIEW) {
        Some((end, _)) => joined[..end].trim_end().to_owned(),
        None => joined,
    }
}

fn label(message: &Message) -> String {
    let said = quoted_reply(&message.text).map_or(&*message.text, |quoted| quoted.rest);
    let text = line(said);
    if !text.is_empty() {
        text
    } else if message.pictures.is_empty() {
        tr("Message").to_owned()
    } else {
        tr("Image attachment").to_owned()
    }
}

/// The words of a reply without its code and its marks of Markdown.
fn prose(text: &str) -> String {
    let mut fenced = false;
    let mut said = Vec::new();
    for raw in text.lines() {
        let row = raw.trim();
        if row.starts_with("```") || row.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || !row.chars().any(char::is_alphanumeric) {
            continue;
        }
        let row = row.trim_start_matches(['#', '>']).trim_start();
        let row = ["- ", "* ", "+ "]
            .iter()
            .find_map(|mark| row.strip_prefix(mark))
            .unwrap_or(row);
        said.push(row.replace("**", "").replace('`', ""));
    }
    line(&said.join(" "))
}

/// The last words of the agent in the turn that the prompt opened.
fn reply(messages: &[Message], prompt: usize) -> String {
    messages[prompt + 1..]
        .iter()
        .take_while(|m| !(m.said() && m.from_user))
        .filter(|m| m.said())
        .map(|m| prose(&m.text))
        .filter(|text| !text.is_empty())
        .last()
        .unwrap_or_default()
}

/// How many marks fit in a chat of this height.
fn capacity(height: Pixels) -> usize {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit = (f32::from(height) * SHARE / PITCH).floor().max(0.) as usize;
    fit.clamp(FEWEST_TICKS, MOST_TICKS)
}

/// Which of `count` places get a mark when there is room for `most`: spread evenly, with both ends and every one of
/// `kept`.
fn ticks(count: usize, kept: &[usize], most: usize) -> Vec<usize> {
    if count <= most {
        return (0..count).collect();
    }
    let last = count - 1;
    let gaps = most.max(2) - 1;
    let mut sampled: Vec<usize> = (0..=gaps)
        .map(|slot| (slot * last + gaps / 2) / gaps)
        .collect();
    let mut held: Vec<usize> = vec![0, last];
    held.extend(kept.iter().filter(|&&at| at < count));
    for &keep in &held {
        if sampled.contains(&keep) {
            continue;
        }
        // Only a neighbour that is neither an end nor kept gives way, so that the ends stay true.
        let nearest = sampled
            .iter()
            .enumerate()
            .filter(|(_, at)| !held.contains(at))
            .min_by_key(|(_, at)| at.abs_diff(keep))
            .map(|(place, _)| place);
        sampled.push(keep);
        if let Some(place) = nearest {
            sampled.remove(place);
        }
    }
    sampled.sort_unstable();
    sampled.dedup();
    sampled
}

/// How long ago a prompt was sent.
fn ago(at: i64) -> String {
    let seconds = jiff::Timestamp::now().as_second().saturating_sub(at);
    let (count, template) = match seconds {
        ..60 => return tr("just now").to_owned(),
        60..3600 => (seconds / 60, "{}m ago"),
        3600..86400 => (seconds / 3600, "{}h ago"),
        _ => (seconds / 86400, "{}d ago"),
    };
    trf(template, &[&count.to_string()])
}

impl Rail {
    pub(super) fn room(&self) -> Bounds<Pixels> {
        self.room.get()
    }
}

impl Workbench {
    /// The prompt that the top of the view is in, or the last one at the end.
    fn active_prompt(chat: &Chat, prompts: &[usize], working: bool) -> Option<usize> {
        if let Some(picked) = chat.rail.picked {
            return Some(picked);
        }
        if place::below(&chat.scroll) <= px(4.) {
            return prompts.last().copied();
        }
        let top = chat.scroll.top_item();
        let folded = chat.folds().hidden;
        prompts
            .iter()
            .rev()
            .find(|&&at| runs::row_of(&chat.messages, working, &folded, at) <= top)
            .or_else(|| prompts.first())
            .copied()
    }

    /// Bring this message to the top of the view.
    pub(super) fn go_to_message(&mut self, message: usize, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let folded = chat.folds().hidden;
        let row = runs::row_of(&chat.messages, Self::works(chat), &folded, message);
        chat.following = false;
        chat.rail.picked = Some(message);
        chat.rail.hovered = None;
        chat.scroll.scroll_to_top_of_item(row);
        cx.notify();
    }

    fn hover_tick(&mut self, message: usize, over: bool, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        if over {
            chat.rail.hovered = Some(message);
        } else if chat.rail.hovered == Some(message) {
            chat.rail.hovered = None;
        }
        cx.notify();
    }

    /// Open the filter of the prompts, or close it.
    pub(super) fn filter_prompts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        if chat.rail.search.take().is_some() {
            chat.composer.input.focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        let count = prompts(&chat.messages).len();
        if count == 0 {
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter your messages")));
        let events = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                let count = this.filtered(cx).len();
                if let Some(search) = this.chat.as_mut().and_then(|c| c.rail.search.as_mut()) {
                    // The latest of what matches.
                    search.chosen = count.saturating_sub(1);
                }
                cx.notify();
            }
        });
        input.focus_handle(cx).focus(window, cx);
        chat.rail.hovered = None;
        chat.rail.search = Some(Search {
            input,
            chosen: count - 1,
            _events: events,
        });
        cx.notify();
    }

    /// The prompts that hold what is written in the filter.
    fn filtered(&self, cx: &App) -> Vec<usize> {
        let Some((chat, search)) = self
            .chat
            .as_ref()
            .and_then(|chat| Some((chat, chat.rail.search.as_ref()?)))
        else {
            return Vec::new();
        };
        let needle = search.input.read(cx).value().trim().to_lowercase();
        prompts(&chat.messages)
            .into_iter()
            .filter(|&at| {
                line(&chat.messages[at].text)
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect()
    }

    fn step_prompt(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = self.filtered(cx).len();
        if let Some(search) = self.chat.as_mut().and_then(|c| c.rail.search.as_mut()) {
            search.chosen = crate::workbench::around(search.chosen, step, count);
            cx.notify();
        }
    }

    fn pick_prompt(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.filtered(cx);
        let chosen = at.or_else(|| {
            let search = self.chat.as_ref()?.rail.search.as_ref()?;
            found.get(search.chosen).copied()
        });
        let Some(message) = chosen else {
            return;
        };
        self.filter_prompts(window, cx);
        self.go_to_message(message, cx);
    }

    fn prompt_search(&self, chat: &Chat, search: &Search, cx: &Context<Self>) -> Div {
        let found = self.filtered(cx);
        let total = prompts(&chat.messages).len();
        let from = search
            .chosen
            .saturating_sub(RESULTS / 2)
            .min(found.len().saturating_sub(RESULTS));
        let results = found.iter().enumerate().skip(from).take(RESULTS);
        let results = results.map(|(at, &message)| {
            div()
                .id(("prompt-result", at))
                .debug_selector(move || format!("prompt-result-{at}"))
                .px_2()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .truncate()
                .when(at == search.chosen, |row| row.bg(cx.theme().accent))
                .child(label(&chat.messages[message]))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_prompt(Some(message), window, cx);
                }))
        });
        div()
            .debug_selector(|| "prompt-search".to_owned())
            .occlude()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                cx.stop_propagation();
                this.step_prompt(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                cx.stop_propagation();
                this.step_prompt(1, cx);
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                cx.stop_propagation();
                this.pick_prompt(None, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                cx.stop_propagation();
                this.filter_prompts(window, cx);
            }))
            .child(Input::new(&search.input).small())
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(trf(
                        "{} of {}",
                        &[&found.len().to_string(), &total.to_string()],
                    )),
            )
            .children(found.is_empty().then_some(tr("No messages match")))
            .children(results)
    }

    fn preview(chat: &Chat, message: usize, cx: &Context<Self>) -> Option<Div> {
        let said = chat.messages.get(message)?;
        let reply = reply(&chat.messages, message);
        Some(
            div()
                .debug_selector(|| "prompt-preview".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .child(div().line_clamp(2).child(label(said)))
                .children((!reply.is_empty()).then(|| {
                    div()
                        .line_clamp(2)
                        .text_color(cx.theme().muted_foreground)
                        .child(reply)
                }))
                .children(said.at.map(ago).map(|ago| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(ago)
                })),
        )
    }

    /// Measures the room of the rail, and draws again when it changed.
    pub(super) fn rail_room(chat: &Chat) -> impl IntoElement + use<> {
        let room = chat.rail.room.clone();
        canvas(
            move |bounds, window, _| {
                if room.replace(bounds) != bounds {
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The marks at the right of the conversation, with the preview or the filter beside them.
    pub(super) fn prompt_rail(&self, chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let room = chat.rail.room.get().size;
        if room.width < NARROWEST {
            return None;
        }
        let prompts = prompts(&chat.messages);
        if prompts.is_empty() {
            return None;
        }
        let pane = chat.pane;
        let working = Self::works(chat);
        let active = Self::active_prompt(chat, &prompts, working);
        let kept: Vec<usize> = [active, chat.rail.hovered]
            .into_iter()
            .flatten()
            .filter_map(|message| prompts.iter().position(|&at| at == message))
            .collect();
        let marks = ticks(prompts.len(), &kept, capacity(room.height));
        let marks = marks.into_iter().map(|at| {
            let message = prompts[at];
            let lit = active == Some(message) || chat.rail.hovered == Some(message);
            div()
                .id(("rail-tick", at))
                .debug_selector(move || format!("rail-tick-{at}"))
                .w_6()
                .h(px(PITCH))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(
                    div()
                        .h(px(2.))
                        .rounded_full()
                        .bg(cx.theme().foreground)
                        .when(lit, Styled::w_5)
                        .when(!lit, |mark| mark.w_2().opacity(0.3)),
                )
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    this.with_chat(pane, |this| this.hover_tick(message, *over, cx));
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_message(message, cx)))
        });
        let preview = || {
            let hovered = chat.rail.hovered?;
            Self::preview(chat, hovered, cx)
        };
        let panel = chat
            .rail
            .search
            .as_ref()
            .map_or_else(preview, |search| Some(self.prompt_search(chat, search, cx)));
        let filter = Button::new("filter-prompts")
            .debug_selector(|| "filter-prompts".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Search)
            .tooltip(tr("Filter your messages"))
            .on_click(cx.listener(|this, _, window, cx| this.filter_prompts(window, cx)));
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .flex()
                .items_center()
                .gap_1()
                .children(panel.map(|panel| panel.w(px(400.)).max_h_full().overflow_hidden()))
                .child(
                    div()
                        .debug_selector(|| "prompt-rail".to_owned())
                        .flex()
                        .flex_col()
                        .items_center()
                        .children(marks)
                        .child(filter),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{capacity, prose, ticks};
    use gpui_kit::px;

    #[test]
    fn a_long_conversation_is_sampled_with_its_ends_and_what_is_kept() {
        assert_eq!(ticks(3, &[], 20), [0, 1, 2]);
        let sampled = ticks(100, &[], 5);
        assert_eq!(sampled, [0, 25, 50, 74, 99]);
        let sampled = ticks(100, &[52], 5);
        assert_eq!(sampled, [0, 25, 52, 74, 99]);
        // Ends do not give way to what is next to them.
        assert_eq!(ticks(100, &[1], 3), [0, 1, 99]);
        assert_eq!(capacity(px(0.)), 3);
        assert_eq!(capacity(px(110.)), 7);
        assert_eq!(capacity(px(2000.)), 20);
    }

    #[test]
    fn a_reply_is_previewed_without_its_code_and_marks() {
        assert_eq!(
            prose("## Done\n\n```sh\nmake\n```\n- **All** `tests` pass\n---"),
            "Done All tests pass"
        );
    }
}
