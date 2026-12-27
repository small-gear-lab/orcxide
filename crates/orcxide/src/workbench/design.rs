//! Design mode in the browser view: what can be done with the element that was picked.
//!
//! The menu and its keys follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/browser-pane/annotate/grab/grab-confirmation-menu.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use crate::design::Picked;
use crate::i18n::tr;

/// The element that was picked, and its picture.
pub(super) struct Grabbed {
    pub(super) picked: Picked,
    pub(super) picture: Option<Arc<Image>>,
}

impl Grabbed {
    pub(super) fn new(picked: Picked, picture: Option<Vec<u8>>) -> Self {
        let picture = picture.map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        Self { picked, picture }
    }
}

impl Workbench {
    pub(super) fn drop_grab(&mut self, cx: &mut Context<Self>) {
        self.browser.grabbed = None;
        cx.notify();
    }

    /// Copy what Orca's "Copy Contents" copies; the next element can then be picked.
    pub(super) fn copy_contents(&mut self, cx: &mut Context<Self>) {
        let Some(grabbed) = self.browser.grabbed.take() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(grabbed.picked.contents()));
        self.browser.said = Some(tr("Copied").into());
        cx.notify();
    }

    pub(super) fn copy_picture(&mut self, cx: &mut Context<Self>) {
        let picture = self.browser.grabbed.as_ref();
        let Some(picture) = picture.and_then(|grabbed| grabbed.picture.clone()) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_image(&picture));
        self.browser.grabbed = None;
        self.browser.said = Some(tr("Copied").into());
        cx.notify();
    }

    /// Keep a picture where the agent can open it, which only the user can read.
    pub(super) fn keep_picture(&mut self, png: &[u8]) -> Option<PathBuf> {
        let directory = self.status_directory.clone()?.join("design");
        let file = directory.join(format!("element-{}.png", self.next_id()));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .and_then(|()| {
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&file)
            })
            .and_then(|mut open| open.write_all(png))
            .ok()
            .map(|()| file)
    }

    /// Put `text` into the prompt of the agent of this workspace, and show its tab. Says why when there is none.
    pub(super) fn tell_agent(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let workspace = self.workspace();
        let found = std::iter::once(workspace.current)
            .chain(0..workspace.tabs.len())
            .find(|&at| workspace.tabs.get(at).is_some_and(|t| t.agent.is_some()))
            .and_then(|at| Some((at, self.panes.get(&workspace.tabs[at].active)?.view.clone())));
        let Some((at, view)) = found else {
            self.browser.said = Some(tr("Start an agent in this workspace first").into());
            cx.notify();
            return false;
        };
        if !view.read(cx).say(&self.reader(None), text) {
            self.browser.said =
                Some(tr("The agent cannot be given text without sending it right now").into());
            cx.notify();
            return false;
        }
        self.show_tab(at, window, cx);
        true
    }

    /// The element, with its picture as a file, to the agent.
    pub(super) fn send_grab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(grabbed) = &self.browser.grabbed else {
            return;
        };
        let mut text = grabbed.picked.contents();
        let png = grabbed.picture.as_ref().map(|image| image.bytes.clone());
        if let Some(file) = png.and_then(|png| self.keep_picture(&png)) {
            text.push_str("\n\nImages (open these files):\n- ");
            text.push_str(&file.display().to_string());
        }
        if self.tell_agent(&format!("{text}\n"), window, cx) {
            self.browser.grabbed = None;
            self.browser.picking = false;
        }
    }

    /// Over the page, what was picked and what can be done with it.
    pub(super) fn grab_menu(grabbed: &Grabbed, cx: &Context<Self>) -> Stateful<Div> {
        let picture = grabbed.picture.clone().map(|picture| {
            div().flex().justify_center().child(
                img(picture)
                    .max_w_full()
                    .max_h(px(160.))
                    .object_fit(ObjectFit::ScaleDown),
            )
        });
        let shot = grabbed.picture.is_some().then(|| {
            button("grab-screenshot", tr("Copy Screenshot"), false, cx)
                .on_click(cx.listener(|this, _, _, cx| this.copy_picture(cx)))
        });
        div()
            .id("grab-menu")
            .debug_selector(|| "grab-menu".to_owned())
            .occlude()
            .absolute()
            .bottom_2()
            .right_2()
            .w(px(380.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .child(div().truncate().child(grabbed.picked.label()))
            .children(picture)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("grab-copy", tr("Copy Contents"), false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_contents(cx))),
                    )
                    .children(shot)
                    .child(
                        button("grab-send", tr("Send to agent"), true, cx).on_click(
                            cx.listener(|this, _, window, cx| this.send_grab(window, cx)),
                        ),
                    )
                    .child(
                        button("grab-cancel", tr("Cancel"), false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.drop_grab(cx))),
                    ),
            )
    }
}
