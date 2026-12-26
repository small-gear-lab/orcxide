//! "Viewport Size": the screens a page can be shown as, instead of one of the size of its room.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 544803b9c:
//! `src/shared/browser/guest-lifecycle/browser-viewport-presets.ts`,
//! `src/main/browser/guest-lifecycle/manager/viewport/browser-viewport-scroll.ts`,
//! `src/main/browser/cdp/input/guest-touch-emulation.ts`, `src/main/browser/identity/browser-tab-identity.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub struct Preset {
    /// What the preset is kept as.
    pub id: &'static str,
    /// The text of the menu, to be translated.
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    /// The pixels of the screen for each of the page.
    pub scale: u32,
    /// Has touch, and the layout of a small screen.
    pub mobile: bool,
}

const fn screen(
    id: &'static str,
    label: &'static str,
    (width, height): (u32, u32),
    scale: u32,
    mobile: bool,
) -> Preset {
    Preset {
        id,
        label,
        width,
        height,
        scale,
        mobile,
    }
}

/// The dimensions of Chrome's developer tools, phones and tablets with two pixels for each.
pub static PRESETS: [Preset; 7] = [
    screen("mobile-s", "Mobile S — 320 × 568", (320, 568), 2, true),
    screen("mobile-m", "Mobile M — 375 × 667", (375, 667), 2, true),
    screen("mobile-l", "Mobile L — 425 × 812", (425, 812), 2, true),
    screen("tablet", "Tablet — 768 × 1024", (768, 1024), 2, true),
    screen("laptop", "Laptop — 1024 × 768", (1024, 768), 1, false),
    screen("laptop-l", "Laptop L — 1440 × 900", (1440, 900), 1, false),
    screen("desktop", "Desktop — 1920 × 1080", (1920, 1080), 1, false),
];

/// The preset kept as `id`.
pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|preset| preset.id == id)
}

/// The pointers a finger screen has.
pub const TOUCH_POINTS: u8 = 5;

/// What a mobile screen says it is, as the Chromium of version `major` on a phone.
pub fn mobile_identity(major: &str) -> Value {
    let brands = |version: &str, other: &str| {
        json!([
            { "brand": "Google Chrome", "version": version },
            { "brand": "Chromium", "version": version },
            { "brand": "Not/A)Brand", "version": other },
        ])
    };
    let full = format!("{major}.0.0.0");
    json!({
        "userAgent": format!("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 \
            (KHTML, like Gecko) CriOS/{full} Mobile/15E148 Safari/604.1"),
        "userAgentMetadata": {
            "brands": brands(major, "24"),
            "fullVersionList": brands(&full, "24.0.0.0"),
            "fullVersion": full,
            "platform": "iOS",
            "platformVersion": "17.0",
            "architecture": "",
            "model": "iPhone",
            "mobile": true,
        },
    })
}

/// How far the pane has been moved over a screen that does not fit its room, from its top left.
pub type Pan = (f32, f32);

/// Where a screen of `size` is drawn in a room of `room`, from the top left of it: in the middle of a wider room, and
/// moved by the pan over what does not fit.
pub fn placed(size: (f32, f32), room: (f32, f32), pan: Pan) -> (f32, f32) {
    let along = |size: f32, room: f32, pan: f32, spare: f32| {
        if size > room {
            -pan.clamp(0., size - room)
        } else {
            spare
        }
    };
    (
        along(size.0, room.0, pan.0, (room.0 - size.0) / 2.),
        along(size.1, room.1, pan.1, 0.),
    )
}

/// The wheel moves the pane before the page, as in Orca: the new pan where `by` can move it, none where the turn is
/// the page's.
pub fn panned(size: (f32, f32), room: (f32, f32), pan: Pan, by: (f32, f32)) -> Option<Pan> {
    let most = ((size.0 - room.0).max(0.), (size.1 - room.1).max(0.));
    let at = (pan.0.clamp(0., most.0), pan.1.clamp(0., most.1));
    let to = (
        (at.0 + by.0).clamp(0., most.0),
        (at.1 + by.1).clamp(0., most.1),
    );
    (to != at).then_some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_is_known_by_its_id() {
        assert_eq!(preset("tablet").map(|preset| preset.width), Some(768));
        assert_eq!(preset("watch"), None);
    }

    #[test]
    fn a_screen_is_put_in_the_middle_or_moved_over() {
        let room = (1000., 800.);
        assert_eq!(placed((400., 300.), room, (50., 50.)), (300., 0.));
        assert_eq!(placed((2000., 500.), room, (50., 0.)), (-50., 0.));
        assert_eq!(placed((500., 1600.), room, (0., 9000.)), (250., -800.));
    }

    #[test]
    fn the_wheel_moves_the_pane_until_its_end() {
        let (size, room) = ((500., 1000.), (1000., 800.));
        assert_eq!(panned(size, room, (0., 0.), (0., 150.)), Some((0., 150.)));
        assert_eq!(panned(size, room, (0., 150.), (0., 150.)), Some((0., 200.)));
        // At the end, and sideways where all is seen, the turn is the page's.
        assert_eq!(panned(size, room, (0., 200.), (0., 50.)), None);
        assert_eq!(panned(size, room, (0., 0.), (80., -10.)), None);
    }

    #[test]
    fn a_mobile_screen_says_it_is_a_phone() {
        let said = mobile_identity("153");
        let agent = said["userAgent"].as_str().unwrap_or_default();
        assert!(
            agent.contains("iPhone") && agent.contains("CriOS/153.0.0.0 Mobile/"),
            "{agent}"
        );
        assert_eq!(said["userAgentMetadata"]["mobile"], true);
    }
}
