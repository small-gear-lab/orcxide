// The icon of a page on its tab, and the globe where there is none, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/tab-bar/browser-tabs/BrowserTab.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The icons of the pages, as they were last read.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use crate::browser::favicon;
use crate::workbench::Workbench;

/// The picture of an icon, by what its bytes start with.
fn picture(bytes: Vec<u8>) -> Option<Image> {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    let format = if starts(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if starts(&[0xff, 0xd8, 0xff]) {
        ImageFormat::Jpeg
    } else if starts(b"GIF8") {
        ImageFormat::Gif
    } else if starts(&[0, 0, 1, 0]) {
        ImageFormat::Ico
    } else if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        ImageFormat::Webp
    } else if starts(b"<svg") || starts(b"<?xml") {
        ImageFormat::Svg
    } else {
        return None;
    };
    Some(Image::from_bytes(format, bytes))
}

impl Workbench {
    /// Read the icon of the page of `tab` anew, once it has loaded or has gone elsewhere.
    pub(super) fn read_favicon(&self, tab: String, window: &Window, cx: &Context<Self>) {
        let profile = self.browser.live.profile.clone();
        let asked = tab.clone();
        let asking = cx.background_spawn(async move { favicon::fetch(&profile, &asked) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await.and_then(picture);
            let _ = this.update(cx, |this, cx| {
                match found {
                    Some(image) => this.browser.favicons.insert(tab, Arc::new(image)),
                    None => this.browser.favicons.remove(&tab),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The icon of the tab `tab`, or a globe.
    pub(super) fn favicon(&self, tab: &str, cx: &Context<Self>) -> AnyElement {
        self.browser.favicons.get(tab).map_or_else(
            || {
                Icon::new(IconName::Globe)
                    .size_4()
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element()
            },
            |image| img(image.clone()).size_4().flex_none().into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::picture;

    #[test]
    fn only_a_picture_is_taken_for_an_icon() {
        assert!(picture(vec![0, 0, 1, 0, 1]).is_some());
        assert!(picture(b"<!DOCTYPE html>".to_vec()).is_none());
    }
}
