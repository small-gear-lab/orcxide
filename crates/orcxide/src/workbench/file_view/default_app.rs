// The button that hands a file to the application of the system is ported from Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/document-media/BinaryFileDefaultAppButton.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The way out of a file that cannot be shown here: the application that the system has for it.

use std::path::Path;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use crate::i18n::tr;
use crate::layout::Id;
use crate::workbench::Workbench;

/// Open `path` with its application; `false` when the system has none, or none that would open it.
fn open(path: &Path) -> bool {
    // `xdg-open` says whether it opened anything, which GPUI's own call does not.
    let done = std::process::Command::new("xdg-open")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    done.is_ok_and(|status| status.success())
}

impl Workbench {
    pub(super) fn default_app_button(id: Id, cx: &Context<Self>) -> Div {
        div().flex().justify_center().p_2().child(
            Button::new(("open-default-app", id))
                .debug_selector(|| "open-default-app".to_owned())
                .label(tr("Open with default app"))
                .outline()
                .small()
                .on_click(cx.listener(move |this, _, _, cx| this.open_with_default_app(id, cx))),
        )
    }

    fn open_with_default_app(&mut self, id: Id, cx: &Context<Self>) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        file.said = None;
        let path = file.path.clone();
        let opened = cx.background_spawn(async move { open(&path) });
        cx.spawn(async move |this, cx| {
            if opened.await {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(file) = this.files.iter_mut().find(|file| file.id == id) {
                    file.said = Some(tr("No app on this computer opened this file.").into());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
