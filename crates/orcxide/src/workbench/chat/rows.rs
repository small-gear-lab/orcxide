// The copy buttons, the pictures and the times of the messages and the way to earlier ones follow Orca
// (https://github.com/stablyai/orca), commit 482c3f763:
//   src/renderer/src/components/native-chat/messages/actions/NativeChatCopyButton.tsx
//   src/renderer/src/components/native-chat/messages/rows/NativeChatMessageTimestamp.tsx
//   src/renderer/src/components/native-chat/messages/rows/NativeChatUserMessageRow.tsx
//   src/renderer/src/components/native-chat/media/images/NativeChatImageAttachments.tsx
//   src/renderer/src/components/native-chat/viewport/history/NativeChatOlderHistoryRow.tsx
//   src/shared/native-chat/transcript/messages/native-chat-message-time.ts
// The wrapping of code follows, at ff0a65441:
//   src/renderer/src/components/native-chat/markdown/code/NativeChatCodeBlock.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a message of the chat shows beside its words, and the loading of earlier messages.

use std::path::PathBuf;
use std::sync::Arc;

use super::link_card::{Asking, LinkCard};
use super::visuals::ShownPage;
use crate::dates;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::Global;
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::{TextView, TextViewState, TextViewStyle};
use gpui_kit::component::{Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use markdown::mdast::Node;
use orcxide_core::split_visuals;
use orcxide_core::{Message, Picture, Shown};

use super::Chat;
use super::context_menu::{Noting, Under, code_at};
use super::fold::{Folded, folds};
use super::html_preview::{HtmlBlock, split_html};
use super::insight;
use super::math::chat_math;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::file_view::{diagrams, math};
use gpui_kit::component::tooltip::Tooltip;

/// How many messages are shown at first, and how many more each load adds.
pub(super) const FIRST: usize = 300;
pub(super) const PAGE: usize = 200;

/// A picture that can be drawn.
#[derive(Debug, Clone)]
pub(in crate::workbench) enum Ready {
    Held(Arc<Image>),
    File(PathBuf),
}

impl From<Ready> for ImageSource {
    fn from(ready: Ready) -> Self {
        match ready {
            Ready::Held(image) => image.into(),
            Ready::File(path) => path.into(),
        }
    }
}

/// Nothing for a picture that can not be drawn.
pub(super) type Drawn = Option<Ready>;

/// One picture, decoded or found.
pub(super) fn drawn_one(picture: &Picture) -> Drawn {
    match picture {
        Picture::Data { mime, base64 } => {
            let format = ImageFormat::from_mime_type(mime)?;
            let bytes = STANDARD.decode(base64.as_bytes()).ok()?;
            Some(Ready::Held(Arc::new(Image::from_bytes(format, bytes))))
        }
        Picture::File(path) => path.is_file().then(|| Ready::File(path.clone())),
    }
}

/// The pictures of each message, decoded once.
pub(super) fn drawn(messages: &[Message]) -> Vec<Vec<Drawn>> {
    let of = |message: &Message| message.pictures.iter().map(drawn_one).collect();
    messages.iter().map(of).collect()
}

/// The time of a message as it is shown on the day `now`.
fn shown_time(at: &ZonedDateTime, now: &ZonedDateTime) -> String {
    let moment = at.datetime();
    if at.date() == now.date() {
        dates::time(moment)
    } else if now.date().yesterday().is_ok_and(|day| day == at.date()) {
        trf("Yesterday {}", &[&dates::time(moment)])
    } else if at.year() == now.year() {
        dates::day_time(moment)
    } else {
        dates::day_year_time(moment)
    }
}

/// The time of a message, with the whole of it under the pointer.
pub(super) fn time(index: usize, at: i64) -> Option<impl IntoElement> {
    let at = Timestamp::from_second(at).ok()?;
    let at = ZonedDateTime::new(at, TimeZone::system());
    let (day, time) = (
        dates::whole_day(at.datetime()),
        dates::seconds(at.datetime()),
    );
    let full = SharedString::from(format!("{day} {time} {}", at.strftime("%Z")));
    let shown = shown_time(&at, &ZonedDateTime::now());
    Some(
        div()
            .id(("time", index))
            .debug_selector(move || format!("time-{index}"))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
            })
            .child(shown),
    )
}

/// The size of the text of the code blocks of the chat, as the settings say.
pub(in crate::workbench) struct CodeSize(pub(in crate::workbench) f32);

/// What draws the `mermaid` blocks of the chats.
pub(in crate::workbench) struct ChatDiagrams {
    pub view: WeakEntity<Workbench>,
    pub drawn: diagrams::Drawn,
}

impl Global for ChatDiagrams {}

impl Global for CodeSize {}

/// The words of a message as Markdown that can be selected, with a button to copy each block of code. A right
/// press on them says what it was on.
#[derive(IntoElement)]
pub(super) struct Words {
    index: usize,
    text: SharedString,
    noting: Noting,
    opens: Option<LinkOpener>,
    /// Where the cards of its links ask; none without previews.
    previews: Option<Asking>,
}

pub(super) fn words(index: usize, text: &str, noting: Noting) -> Words {
    Words {
        index,
        text: keep_line_breaks(&chat_math(&insight::quoted(text))).into(),
        noting,
        opens: None,
        previews: None,
    }
}

/// `text` with each line break of its prose made a hard one: a chat shows the lines as they were written, as Orca's
/// does (`src/shared/markdown/remark-line-breaks.ts`), where Markdown would run them into one. Two spaces do that, so
/// that what is copied of the source reads as before.
fn keep_line_breaks(text: &str) -> String {
    fn find(node: &Node, text: &str, ends: &mut Vec<usize>) {
        if let Node::Text(here) = node
            && let Some(place) = &here.position
        {
            let start = place.start.offset;
            let span = text.get(start..place.end.offset).unwrap_or_default();
            ends.extend(span.match_indices('\n').map(|(at, _)| {
                let at = start + at;
                at - usize::from(text[..at].ends_with('\r'))
            }));
        }
        for child in node.children().into_iter().flatten() {
            find(child, text, ends);
        }
    }
    let mut ends = Vec::new();
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.math_flow = true;
    options.constructs.math_text = true;
    if let Ok(tree) = markdown::to_mdast(text, &options) {
        find(&tree, text, &mut ends);
    }
    let mut kept = text.to_owned();
    for at in ends.into_iter().rev() {
        kept.insert_str(at, "  ");
    }
    kept
}

impl RenderOnce for Words {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            index,
            text,
            noting,
            opens,
            previews,
        } = self;
        // The state is held here to ask it what is under the pointer.
        let first = text.clone();
        let state = window.use_keyed_state(("said", index), cx, move |_, cx| {
            TextViewState::markdown(&first, cx).hit_testable(true)
        });
        state.update(cx, |state, cx| state.set_text(&text, cx));
        let hovered = window.use_keyed_state(("said-link", index), cx, |_, _| None::<SharedString>);
        let size = cx.try_global::<CodeSize>().map_or(12.0, |size| size.0);
        // As in Orca a long line of code is scrolled to until the button of a block wraps it. The style of code is
        // one for all the blocks of a text, so the button of any of them is for them all.
        let wrapped = window.use_keyed_state(("said-wrap", index), cx, |_, _| false);
        let mut code = StyleRefinement::default().text_size(px(size));
        if !*wrapped.read(cx) {
            code.overflow.x = Some(Overflow::Scroll);
            code = code.whitespace_nowrap();
        }
        let mut extensions = math::extensions().plugin(insight::Callouts);
        if let Some(chats) = cx.try_global::<ChatDiagrams>() {
            extensions = extensions.plugin(diagrams::Diagrams {
                view: chats.view.clone(),
                id: None,
                drawn: chats.drawn.clone(),
            });
        }
        let view = TextView::new(&state)
            .markdown_extensions(extensions)
            .style(TextViewStyle::default().code_block(code))
            .selectable(true)
            .code_block_actions(move |block, _, cx| {
                let start = block.span.map_or(0, |span| span.start);
                let copy = Clipboard::new(ElementId::Name(format!("code-{index}-{start}").into()))
                    .value(block.code())
                    .tooltip(tr("Copy code"));
                h_flex()
                    .child(wrap_button(index, start, &wrapped, cx))
                    .child(copy)
            })
            .on_link_hover({
                let hovered = hovered.clone();
                move |address, _, cx| {
                    hovered.update(cx, |hovered, _| *hovered = address.cloned());
                }
            })
            .map(|view| match opens {
                Some(opens) => view
                    .on_link_click(move |address, click, window, cx| {
                        opens(address, click, window, cx);
                    })
                    .link_tooltip(move |address, window, cx| {
                        let card = previews
                            .as_ref()
                            .and_then(|asking| LinkCard::of(address, asking, cx));
                        card.map_or_else(
                            || Tooltip::new(address.clone()).build(window, cx),
                            Into::into,
                        )
                    }),
                None => view,
            });
        div()
            .debug_selector(move || format!("words-{index}"))
            .capture_any_mouse_down(move |event, _, cx| {
                if event.button != MouseButton::Right {
                    return;
                }
                let read = state.read(cx);
                let offset = read
                    .source_offset_for_point(event.position)
                    .map(|hit| hit.offset());
                let selected = read.selected_source_range();
                let under = Under::Words {
                    code: offset.and_then(|offset| code_at(&text, offset)),
                    link: hovered.read(cx).as_ref().map(ToString::to_string),
                    in_selection: offset
                        .zip(selected)
                        .is_some_and(|(at, range)| range.contains(&at)),
                };
                noting(under, cx);
            })
            .child(view)
    }
}

/// The button that wraps the long lines of code, or takes the wrapping back.
fn wrap_button(index: usize, start: usize, wrapped: &Entity<bool>, cx: &App) -> Button {
    let on = *wrapped.read(cx);
    let wrapped = wrapped.clone();
    Button::new(ElementId::Name(format!("wrap-{index}-{start}").into()))
        .ghost()
        .xsmall()
        .icon(IconName::TextWrap)
        .selected(on)
        .tooltip(if on {
            tr("Disable line wrap")
        } else {
            tr("Wrap lines")
        })
        .on_click(move |_, _, cx| {
            wrapped.update(cx, |wrapped, cx| {
                *wrapped = !*wrapped;
                cx.notify();
            });
        })
}

fn picture(source: &Drawn, cx: &App) -> AnyElement {
    let frame = div()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border);
    match source {
        Some(source) => frame
            .debug_selector(|| "chat-picture".to_owned())
            .child(
                img(ImageSource::from(source.clone()))
                    .max_w(px(256.))
                    .max_h(px(160.))
                    .object_fit(ObjectFit::Contain),
            )
            .into_any_element(),
        None => frame
            .p_2()
            .child(tr("Image unavailable"))
            .into_any_element(),
    }
}

/// What a press on a link does.
pub(super) type LinkOpener = Box<dyn Fn(&str, &ClickEvent, &mut Window, &mut App) + Send + Sync>;

/// What a press on the picture at a place among those of a message does.
pub(super) type PictureOpener = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Where the keys of the words between pages start: apart from those of messages.
const PARTS: usize = 1 << 40;

/// What stands in the row of a message beside what the message itself has.
pub(super) struct Said<'a> {
    /// The words without the quote of a reply.
    pub(super) words: &'a str,
    pub(super) opens: LinkOpener,
    pub(super) previews: Option<Asking>,
    pub(super) enlarges: PictureOpener,
    pub(super) quoted: Option<AnyElement>,
    pub(super) reply: Option<Div>,
    pub(super) noting: Noting,
    /// Whether a page that the words name is shown.
    pub(super) shows_visuals: bool,
    /// The words may still grow.
    pub(super) growing: bool,
}

/// The words of a message: those of Markdown, with the pages that are drawn in their places.
struct Text<'a> {
    index: usize,
    words: &'a str,
    shows_visuals: bool,
    /// A long message of the user is folded.
    folds: bool,
    growing: bool,
    opens: LinkOpener,
    previews: Option<Asking>,
    noting: Noting,
}

impl Text<'_> {
    fn shown(self) -> Div {
        let index = self.index;
        let (shown, after) = if self.shows_visuals {
            split_visuals(self.words)
        } else {
            (Vec::new(), self.words.to_owned())
        };
        let part = |key: usize, before: &str| {
            let mut words = words(key, before, self.noting.clone());
            words.previews.clone_from(&self.previews);
            words
        };
        let mut all = div().flex().flex_col();
        for (at, (before, visual)) in shown.into_iter().enumerate() {
            let key = index * 16 + at;
            if !before.trim().is_empty() {
                all = all.child(part(key + PARTS, &before));
            }
            all = all.child(ShownPage { key, visual });
        }
        // A block with a whole page can be looked at as the page.
        let (documents, after) = split_html(&after);
        for (at, (before, document)) in documents.into_iter().enumerate() {
            let key = index * 16 + at;
            if !before.trim().is_empty() {
                all = all.child(part(key + 2 * PARTS, &before));
            }
            all = all.child(HtmlBlock {
                key: key + 3 * PARTS,
                document,
                growing: self.growing,
                noting: self.noting.clone(),
            });
        }
        if after.trim().is_empty() {
            return all;
        }
        let mut words = words(index, &after, self.noting);
        words.opens = Some(self.opens);
        words.previews = self.previews;
        if self.folds && folds(&after) {
            let words = words.into_any_element();
            return all.child(Folded { index, words });
        }
        all.child(words)
    }
}

/// What was said, under who said it: its pictures, its words, and on hover the buttons and its time.
pub(super) fn said_row(
    index: usize,
    message: &Message,
    said: Said<'_>,
    pictures: &[Drawn],
    cx: &App,
) -> AnyElement {
    let who = if message.from_user {
        tr("You")
    } else {
        tr("Agent")
    };
    let group = SharedString::from(format!("said-{index}"));
    let copy = (!message.text.is_empty()).then(|| {
        div().debug_selector(move || format!("copy-{index}")).child(
            Clipboard::new(("copy", index))
                .value(message.text.clone())
                .tooltip(tr("Copy message"))
                .xsmall(),
        )
    });
    let text = Text {
        index,
        words: said.words,
        // Only an agent shows pages, and only where visuals are on.
        shows_visuals: !message.from_user && said.shows_visuals,
        folds: message.from_user,
        growing: said.growing,
        opens: said.opens,
        previews: said.previews,
        noting: said.noting.clone(),
    };
    div()
        .debug_selector(move || format!("said-{index}"))
        .capture_any_mouse_down({
            let noting = said.noting.clone();
            move |event, _, cx| {
                if event.button == MouseButton::Right {
                    noting(Under::Message(index), cx);
                }
            }
        })
        .group(group.clone())
        .flex()
        .flex_col()
        .child(div().font_weight(FontWeight::BOLD).child(who))
        .when(!pictures.is_empty(), |row| {
            let pictures = pictures.iter().enumerate().map(|(at, source)| {
                let enlarges = said.enlarges.clone();
                let noting = said.noting.clone();
                let held = source.clone();
                let frame = div()
                    .id(("picture", index * 100 + at))
                    .capture_any_mouse_down(move |event, _, cx| {
                        if event.button == MouseButton::Right
                            && let Some(picture) = held.clone()
                        {
                            noting(Under::Picture(picture), cx);
                        }
                    })
                    .debug_selector(move || format!("picture-{index}-{at}"))
                    .child(picture(source, cx));
                match source {
                    Some(_) => frame
                        .cursor_pointer()
                        .on_click(move |_, window, cx| enlarges(at, window, cx))
                        .into_any_element(),
                    None => frame.into_any_element(),
                }
            });
            row.child(div().flex().flex_wrap().gap_2().children(pictures))
        })
        .children(said.quoted)
        .when(!text.words.is_empty(), |row| row.child(text.shown()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .h_6()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .invisible()
                .group_hover(group, Styled::visible)
                .children(copy)
                .children(said.reply)
                .children(message.at.and_then(|at| time(index, at))),
        )
        .into_any_element()
}

impl Chat {
    /// Take what was read. It is shown at its end while that is followed; what was at the top stays there when
    /// earlier messages come above it.
    pub(super) fn show(&mut self, shown: Shown, pictures: Vec<Vec<Drawn>>) {
        let earlier = self.earlier.take();
        let added = earlier.map(|before| shown.messages.len().saturating_sub(before));
        self.messages = shown.messages;
        self.pictures = pictures;
        self.more = shown.more;
        self.plan = shown.plan;
        self.background = shown.background;
        self.context = shown.context;
        self.model = shown.model;
        self.named = shown.named;
        self.unrewindable = shown.older_history.then_some("This older Codex chat can't go back to an earlier message. Start a new chat to use Rewind to here.");
        self.spent = shown.limit;
        match added {
            // At rest or not, the rows above a message are the same.
            Some(added) => {
                self.following = false;
                let folds = self.folds();
                let row = super::runs::row_of(&self.messages, false, &folds, added);
                self.scroll.scroll_to_top_of_item(row);
            }
            // Who reads further up keeps their place.
            None if self.following => self.scroll.scroll_to_bottom(),
            None => {}
        }
    }
}

impl Workbench {
    /// Read the conversation again with earlier messages.
    fn load_earlier(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_mut().filter(|c| c.earlier.is_none()) else {
            return;
        };
        chat.limit += PAGE;
        chat.earlier = Some(chat.messages.len());
        if let Some((_, modified)) = &mut chat.read {
            *modified = std::time::SystemTime::UNIX_EPOCH;
        }
        self.read_chat(window, cx);
        cx.notify();
    }

    pub(super) fn older_row(loading: bool, cx: &Context<Self>) -> Div {
        let label = if loading {
            tr("Loading…")
        } else {
            tr("Load earlier messages")
        };
        div()
            .debug_selector(|| "load-earlier".to_owned())
            .flex()
            .justify_center()
            .child(
                Button::new("load-earlier")
                    .ghost()
                    .xsmall()
                    .label(label)
                    .on_click(cx.listener(|this, _, window, cx| this.load_earlier(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use jiff::ZonedDateTime;

    #[test]
    fn the_lines_of_prose_stay_apart_and_code_stays_as_it_is() {
        let kept = super::keep_line_breaks;
        assert_eq!(kept("one\ntwo\r\n三行目"), "one  \ntwo  \r\n三行目");
        assert_eq!(kept("- a\n  b\n\nc **d**\ne"), "- a  \n  b\n\nc **d**  \ne");
        for same in [
            "one\n\ntwo",
            "```\na\nb\n```",
            "| a |\n| - |\n| b |",
            "- a\n- b",
        ] {
            assert_eq!(kept(same), same);
        }
    }

    #[test]
    fn a_time_names_its_day_when_it_is_not_today() {
        let zoned = |text: &str| text.parse::<ZonedDateTime>().expect("time");
        let now = zoned("2026-03-02T09:00:00+00:00[UTC]");
        let shown = |at: &str| super::shown_time(&zoned(at), &now);
        assert_eq!(shown("2026-03-02T08:05:00+00:00[UTC]"), "8:05 AM");
        assert_eq!(
            shown("2026-03-01T23:00:00+00:00[UTC]"),
            "Yesterday 11:00 PM"
        );
        assert_eq!(shown("2026-02-01T23:00:00+00:00[UTC]"), "Feb 1, 11:00 PM");
        assert_eq!(
            shown("2025-02-01T23:00:00+00:00[UTC]"),
            "Feb 1, 2025, 11:00 PM"
        );
    }
}
