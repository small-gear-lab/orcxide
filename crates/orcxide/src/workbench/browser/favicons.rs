// The icon of a page on its tab, and the globe where there is none, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/tab-bar/browser-tabs/BrowserTab.tsx
// and the icons in the lists of addresses:
//   src/renderer/src/components/browser-pane/assemble-chrome/address-bar/browser-address-bar-suggestions.ts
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

/// What the pages of one site share their icon by.
fn site(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    let with_port = |port| format!("{host}:{port}");
    Some(url.port().map_or_else(|| host.to_owned(), with_port))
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
                this.keep_favicon(tab, found.map(Arc::new));
                cx.notify();
            });
        })
        .detach();
    }

    fn keep_favicon(&mut self, tab: String, found: Option<Arc<Image>>) {
        let Some(image) = found else {
            self.browser.favicons.remove(&tab);
            return;
        };
        let page = self.browser.tabs.iter().find(|page| page.id == tab);
        if let Some(site) = page.and_then(|page| site(&page.url)) {
            self.browser.site_icons.insert(site, image.clone());
        }
        self.browser.favicons.insert(tab, image);
    }

    /// The icon of the site of `url`, as one of its pages had it, or a globe.
    pub(super) fn site_icon(&self, url: &str, cx: &Context<Self>) -> AnyElement {
        icon(
            site(url).and_then(|site| self.browser.site_icons.get(&site)),
            cx,
        )
    }

    /// The icon of the tab `tab`, or a globe.
    pub(super) fn favicon(&self, tab: &str, cx: &Context<Self>) -> AnyElement {
        icon(self.browser.favicons.get(tab), cx)
    }
}

fn icon(image: Option<&Arc<Image>>, cx: &Context<Workbench>) -> AnyElement {
    image.map_or_else(
        || {
            Icon::new(IconName::Globe)
                .size_4()
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .into_any_element()
        },
        |image| img(image.clone()).size_4().flex_none().into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{picture, site};

    #[test]
    fn only_a_picture_is_taken_for_an_icon() {
        assert!(picture(vec![0, 0, 1, 0, 1]).is_some());
        assert!(picture(b"<!DOCTYPE html>".to_vec()).is_none());
    }

    #[test]
    fn the_pages_of_a_site_share_their_icon() {
        assert_eq!(site("https://www.a.test/x").as_deref(), Some("a.test"));
        assert_eq!(
            site("http://localhost:3000/").as_deref(),
            Some("localhost:3000")
        );
        assert_eq!(site("about:blank"), None);
    }
}
