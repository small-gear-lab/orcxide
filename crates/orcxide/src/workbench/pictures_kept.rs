// The chips of the pictures on the title of a pane, their preview and their wording follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/terminal-pane/titles/TerminalRecentImages.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pictures that were dropped or pasted into a pane, on its title: a click shows one, the pointer over it shows
//! what it is.

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;
use jiff::tz::TimeZone;

use super::Workbench;
use crate::i18n::tr;
use crate::layout::Id;
use crate::terminal_view::Recent;

/// What is said under the preview: the kind of the file, its size and when it came.
fn about(image: &Recent) -> String {
    let kind = image
        .path
        .extension()
        .map(|extension| extension.to_string_lossy().to_uppercase());
    let size = std::fs::metadata(&image.path).ok().map(|file| {
        #[expect(clippy::cast_precision_loss, reason = "shown with one digit")]
        let kilobytes = file.len() as f64 / 1024.0;
        if kilobytes < 1024.0 {
            format!("{kilobytes:.1} KB")
        } else {
            format!("{:.1} MB", kilobytes / 1024.0)
        }
    });
    let time = TimeZone::system()
        .to_datetime(image.added)
        .strftime("%R")
        .to_string();
    kind.into_iter()
        .chain(size)
        .chain(std::iter::once(time))
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

impl Workbench {
    pub(super) fn picture_chips(&self, pane: Id, cx: &Context<Self>) -> Option<Div> {
        if !self.terminal.header_image_previews {
            return None;
        }
        let view = &self.panes.get(&pane)?.view;
        let images = view.read(cx).recent_pictures();
        if images.is_empty() {
            return None;
        }
        let chips = images.iter().enumerate().map(|(at, image)| {
            let name: SharedString = if image.pasted {
                tr("Pasted image").into()
            } else {
                let name = image.path.file_name().unwrap_or_default();
                name.to_string_lossy().into_owned().into()
            };
            let (path, preview, said) = (image.path.clone(), image.path.clone(), name.clone());
            let shown = image.clone();
            let workbench = cx.weak_entity();
            let menu_path = image.path.clone();
            div()
                .id(("recent-picture", pane * 4 + at as u64))
                .debug_selector(move || format!("recent-picture-{at}"))
                .max_w_32()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(cx.theme().accent))
                .child(Icon::new(IconName::Image).size_3())
                .child(div().truncate().child(name))
                .tooltip(move |window, cx| {
                    let (preview, said, about) = (preview.clone(), said.clone(), about(&shown));
                    Tooltip::element(move |_, cx| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(img(preview.clone()).max_w_64().max_h(px(144.0)))
                            .child(div().text_xs().child(said.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(about.clone()),
                            )
                    })
                    .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.view_file(&path, window, cx);
                }))
                .context_menu(move |menu, _, _| {
                    let (open, copy, reveal) =
                        (menu_path.clone(), menu_path.clone(), menu_path.clone());
                    let workbench = workbench.clone();
                    menu.item(PopupMenuItem::new(tr("Open preview")).on_click(
                        move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.view_file(&open, window, cx);
                            });
                        },
                    ))
                    .item(
                        PopupMenuItem::new(tr("Copy path")).on_click(move |_, _, cx| {
                            let path = copy.to_string_lossy().into_owned();
                            cx.write_to_clipboard(ClipboardItem::new_string(path));
                        }),
                    )
                    .item(
                        PopupMenuItem::new(tr("Open Containing Folder"))
                            .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                    )
                })
        });
        Some(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap_1()
                .children(chips),
        )
    }
}
