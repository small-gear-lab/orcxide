// Enlarging a picture, going through those of the conversation and saving one follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/media/images/gallery/NativeChatImageGalleryDialog.tsx
//   src/renderer/src/components/native-chat/media/images/NativeChatImageDownloadButton.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A picture of the chat, enlarged over it.

use std::fs;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;

use super::Chat;
use super::rows::Ready;
use crate::browser::downloads::directory;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// Where a picture is: the message, and its place among those of the message.
pub(super) type Place = (usize, usize);

/// The pictures of the conversation that can be drawn, in their order.
fn gallery(chat: &Chat) -> Vec<(Place, Ready)> {
    chat.pictures
        .iter()
        .enumerate()
        .flat_map(|(message, pictures)| {
            pictures
                .iter()
                .enumerate()
                .filter_map(move |(at, ready)| Some(((message, at), ready.clone()?)))
        })
        .collect()
}

/// The name a picture is saved under when its file has none to give.
fn file_name(ready: &Ready) -> String {
    match ready {
        Ready::File(path) => path
            .file_name()
            .map_or_else(|| "image".to_owned(), |n| n.to_string_lossy().into_owned()),
        Ready::Held(image) => format!("image.{}", image.format.extension()),
    }
}

impl Workbench {
    /// What a press on a picture of the message at `index` does.
    pub(super) fn picture_opener(index: usize, cx: &Context<Self>) -> super::rows::PictureOpener {
        let workbench = cx.weak_entity();
        std::rc::Rc::new(move |at, window, cx| {
            let _ = workbench.update(cx, |this, cx| this.enlarge((index, at), window, cx));
        })
    }

    fn enlarge(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.enlarged = Some(place);
            // The keys that go through the pictures are not for the field.
            self.overlay_focus.focus(window, cx);
            cx.notify();
        }
    }

    fn close_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.enlarged = None;
            chat.composer.input.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    fn step_picture(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let pictures = gallery(chat);
        let Some(at) = chat
            .enlarged
            .and_then(|place| pictures.iter().position(|(p, _)| *p == place))
        else {
            return;
        };
        // The ends are ends; the gallery does not go around.
        if let Some((place, _)) = at
            .checked_add_signed(by)
            .and_then(|next| pictures.get(next))
        {
            chat.enlarged = Some(*place);
            cx.notify();
        }
    }

    /// Take the keys of the enlarged picture; false when there is none.
    pub(super) fn picture_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.chat.as_ref().is_none_or(|c| c.enlarged.is_none()) {
            return false;
        }
        match key {
            "escape" => self.close_picture(window, cx),
            "left" => self.step_picture(-1, cx),
            "right" => self.step_picture(1, cx),
            _ => return false,
        }
        true
    }

    /// Ask where to save the enlarged picture, and save it there.
    fn save_picture(ready: Ready, window: &Window, cx: &Context<Self>) {
        let home = std::env::home_dir().unwrap_or_default();
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.filter(|path| path.is_absolute());
        let directory = directory(&home, &config.unwrap_or_else(|| home.join(".config")));
        let asked = cx.prompt_for_new_path(&directory, Some(&file_name(&ready)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = asked.await else {
                return;
            };
            let saved = cx
                .background_spawn(async move {
                    match ready {
                        Ready::File(path) => fs::copy(path, &target).map(drop),
                        Ready::Held(image) => fs::write(&target, &image.bytes),
                    }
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

    pub(super) fn enlarged_view(chat: &Chat, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let place = chat.enlarged?;
        let pictures = gallery(chat);
        let at = pictures.iter().position(|(p, _)| *p == place)?;
        let ready = pictures[at].1.clone();
        let count = pictures.len();
        let tool = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .small()
                .icon(icon)
                .tooltip(tr(label))
        };
        let saved = ready.clone();
        let bar = div()
            .flex()
            .justify_end()
            .items_center()
            .gap_2()
            .child(trf(
                "{} of {}",
                &[&(at + 1).to_string(), &count.to_string()],
            ))
            .child(
                tool("picture-previous", IconName::ChevronLeft, "Previous image")
                    .disabled(at == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_picture(-1, cx))),
            )
            .child(
                tool("picture-next", IconName::ChevronRight, "Next image")
                    .disabled(at + 1 == count)
                    .on_click(cx.listener(|this, _, _, cx| this.step_picture(1, cx))),
            )
            .child(
                tool("picture-download", IconName::Download, "Download").on_click(cx.listener(
                    move |_, _, window, cx| Self::save_picture(saved.clone(), window, cx),
                )),
            )
            .child(
                tool("picture-close", IconName::Close, "Close")
                    .on_click(cx.listener(|this, _, window, cx| this.close_picture(window, cx))),
            );
        Some(
            div()
                .id("enlarged-picture")
                .debug_selector(|| "enlarged-picture".to_owned())
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .bg(cx.theme().background.opacity(0.96))
                .child(bar)
                .child(
                    div().flex_1().min_h_0().child(
                        img(ImageSource::from(ready))
                            .size_full()
                            .object_fit(ObjectFit::ScaleDown),
                    ),
                ),
        )
    }
}
