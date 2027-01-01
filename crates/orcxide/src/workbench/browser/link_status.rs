// Where the link under the pointer leads, at the foot of the page, follows Orca (https://github.com/stablyai/orca),
// commit 219953a35e:
//   src/renderer/src/components/browser-pane/assemble-chrome/feedback/browser-link-status-bubble.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The status bubble of the link under the pointer.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::browser::kagi;
use crate::workbench::Workbench;

/// How much of the end of an address stays when its middle is cut.
const TAIL: usize = 20;
/// How much of its start is shown at most.
const HEAD: usize = 512;
/// How near to the bubble the pointer may come before it steps to the other corner.
const PADDING: f32 = 20.;
const HEIGHT: f32 = 24.;

/// An address as its start, which may be cut short, and its end, which is kept whole.
fn split(url: &str) -> (String, String) {
    let origin = url
        .find("://")
        .map(|scheme| scheme + 3)
        .map(|host| url[host..].find('/').map_or(url.len(), |end| host + end))
        .or_else(|| url.find(':').map(|colon| colon + 1))
        .unwrap_or(0);
    let ends = url.char_indices().rev().nth(TAIL - 1);
    let mut at = ends.map_or(0, |(at, _)| at).max(origin);
    while !url.is_char_boundary(at) {
        at -= 1;
    }
    let (head, tail) = url.split_at(at);
    let head = match head.char_indices().nth(HEAD) {
        Some((cut, _)) => format!("{}…", &head[..cut]),
        None => head.to_owned(),
    };
    (head, tail.to_owned())
}

/// Whether the pointer is where the bubble stands, at the left of a room of `height`; `at` is from the top left.
fn under_bubble((x, y): (f32, f32), width: f32, height: f32) -> bool {
    x >= 0. && x <= width + PADDING && y <= height && y >= height - HEIGHT - PADDING
}

impl Workbench {
    pub(super) fn link_status(&self, cx: &Context<Self>) -> Option<Div> {
        let url = self.browser.live.link()?;
        let (head, tail) = split(&kagi::redacted(url));
        let area = self.browser.area.get();
        let widest = (f32::from(area.size.width) / 3.).max(320.);
        let at = self.browser.pointer - area.origin;
        // Like Firefox, it steps to the other corner when the pointer is where it would be.
        let aside = under_bubble(
            (f32::from(at.x), f32::from(at.y)),
            widest,
            f32::from(area.size.height),
        );
        // Grown, it may take the whole foot of the page; one that stepped aside stays narrow, so that it cannot
        // grow back under the pointer.
        let whole = f32::from(area.size.width) - 8.;
        let room = if self.browser.live.link_expanded() && !aside {
            whole
        } else {
            widest.min(whole)
        };
        let bubble = div()
            .debug_selector(|| "link-status".to_owned())
            .absolute()
            .bottom_1()
            .flex()
            .max_w(px(room))
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_xs()
            .px_2()
            .py_0p5()
            .child(div().min_w_0().truncate().child(head))
            .child(div().flex_none().whitespace_nowrap().child(tail));
        Some(if aside {
            bubble.right_1()
        } else {
            bubble.left_1()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{split, under_bubble};

    #[test]
    fn the_middle_of_a_long_address_is_cut_and_its_site_is_not() {
        let (head, tail) = split("https://example.com/a/very/long/path/to/the/page.html");
        assert_eq!(head, "https://example.com/a/very/long/p");
        assert_eq!(tail, "ath/to/the/page.html");
        let (head, tail) = split("https://a-host-name.example.org/x");
        assert_eq!(head, "https://a-host-name.example.org");
        assert_eq!(tail, "/x");
        assert_eq!(
            split("mailto:a@b"),
            ("mailto:".to_owned(), "a@b".to_owned())
        );
        let (head, tail) =
            split("https://example.com/ああああああああああああああああああああああ");
        assert_eq!((head.chars().count(), tail.chars().count()), (22, 20));
    }

    #[test]
    fn the_bubble_steps_aside_from_the_pointer() {
        assert!(under_bubble((10., 590.), 320., 600.));
        assert!(!under_bubble((10., 300.), 320., 600.));
        assert!(!under_bubble((500., 590.), 320., 600.));
    }
}
