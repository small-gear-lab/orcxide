// The copy buttons, the pictures and the times of the messages and the way to earlier ones follow Orca
// (https://github.com/stablyai/orca), commit 482c3f763:
//   src/renderer/src/components/native-chat/messages/actions/NativeChatCopyButton.tsx
//   src/renderer/src/components/native-chat/messages/rows/NativeChatMessageTimestamp.tsx
//   src/renderer/src/components/native-chat/messages/rows/NativeChatUserMessageRow.tsx
//   src/renderer/src/components/native-chat/media/images/NativeChatImageAttachments.tsx
//   src/renderer/src/components/native-chat/viewport/history/NativeChatOlderHistoryRow.tsx
//   src/shared/native-chat/transcript/messages/native-chat-message-time.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a message of the chat shows beside its words, and the loading of earlier messages.

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::Global;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use orcxide_core::{Message, Picture, Shown};

use super::Chat;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use gpui_kit::component::tooltip::Tooltip;

/// How many messages are shown at first, and how many more each load adds.
pub(super) const FIRST: usize = 300;
pub(super) const PAGE: usize = 200;

/// A picture that can be drawn.
#[derive(Debug, Clone)]
pub(super) enum Ready {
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

/// The pictures of each message, decoded once.
pub(super) fn drawn(messages: &[Message]) -> Vec<Vec<Drawn>> {
    let one = |picture: &Picture| match picture {
        Picture::Data { mime, base64 } => {
            let format = ImageFormat::from_mime_type(mime)?;
            let bytes = STANDARD.decode(base64.as_bytes()).ok()?;
            Some(Ready::Held(Arc::new(Image::from_bytes(format, bytes))))
        }
        Picture::File(path) => path.is_file().then(|| Ready::File(path.clone())),
    };
    let of = |message: &Message| message.pictures.iter().map(one).collect();
    messages.iter().map(of).collect()
}

/// The time of a message as it is shown on the day `now`.
fn shown_time(at: &ZonedDateTime, now: &ZonedDateTime) -> String {
    let time = at.strftime("%H:%M").to_string();
    if at.date() == now.date() {
        time
    } else if now.date().yesterday().is_ok_and(|day| day == at.date()) {
        trf("Yesterday {}", &[&time])
    } else if at.year() == now.year() {
        format!("{} {time}", at.strftime("%m/%d"))
    } else {
        format!("{} {time}", at.strftime("%Y/%m/%d"))
    }
}

/// The time of a message, with the whole of it under the pointer.
fn time(index: usize, at: i64) -> Option<impl IntoElement> {
    let at = Timestamp::from_second(at).ok()?;
    let at = ZonedDateTime::new(at, TimeZone::system());
    let full = SharedString::from(at.strftime("%A, %Y/%m/%d %H:%M:%S %Z").to_string());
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

impl Global for CodeSize {}

/// The words of a message as Markdown that can be selected, with a button to copy each block of code.
pub(super) fn words(index: usize, text: &str, cx: &App) -> TextView {
    let size = cx.try_global::<CodeSize>().map_or(12.0, |size| size.0);
    let code = StyleRefinement::default().text_size(px(size));
    TextView::markdown(("said", index), text.to_owned())
        .style(TextViewStyle::default().code_block(code))
        .selectable(true)
        .code_block_actions(move |block, _, _| {
            let start = block.span.map_or(0, |span| span.start);
            Clipboard::new(ElementId::Name(format!("code-{index}-{start}").into()))
                .value(block.code())
                .tooltip(tr("Copy code"))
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

/// What stands in the row of a message beside what the message itself has.
pub(super) struct Said<'a> {
    /// The words without the quote of a reply.
    pub(super) words: &'a str,
    pub(super) opens: LinkOpener,
    pub(super) enlarges: PictureOpener,
    pub(super) quoted: Option<AnyElement>,
    pub(super) reply: Option<Div>,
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
    div()
        .debug_selector(move || format!("said-{index}"))
        .group(group.clone())
        .flex()
        .flex_col()
        .child(div().font_weight(FontWeight::BOLD).child(who))
        .when(!pictures.is_empty(), |row| {
            let pictures = pictures.iter().enumerate().map(|(at, source)| {
                let enlarges = said.enlarges.clone();
                let frame = div()
                    .id(("picture", index * 100 + at))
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
        .when(!said.words.is_empty(), |row| {
            let opens = said.opens;
            row.child(
                words(index, said.words, cx)
                    .on_link_click(move |address, click, window, cx| {
                        opens(address, click, window, cx);
                    })
                    .link_tooltip(|address, window, cx| {
                        Tooltip::new(address.clone()).build(window, cx)
                    }),
            )
        })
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
        self.spent = shown.limit;
        match added {
            // At rest or not, the rows above a message are the same.
            Some(added) => {
                self.following = false;
                let row = super::runs::row_of(&self.messages, false, added);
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
    fn a_time_names_its_day_when_it_is_not_today() {
        let zoned = |text: &str| text.parse::<ZonedDateTime>().expect("time");
        let now = zoned("2026-03-02T09:00:00+00:00[UTC]");
        let shown = |at: &str| super::shown_time(&zoned(at), &now);
        assert_eq!(shown("2026-03-02T08:05:00+00:00[UTC]"), "08:05");
        assert_eq!(shown("2026-03-01T23:00:00+00:00[UTC]"), "Yesterday 23:00");
        assert_eq!(shown("2026-02-01T23:00:00+00:00[UTC]"), "02/01 23:00");
        assert_eq!(shown("2025-02-01T23:00:00+00:00[UTC]"), "2025/02/01 23:00");
    }
}
