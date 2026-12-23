//! The colors, corners and typeface of the window.
//!
//! The colors are ported from Orca (<https://github.com/stablyai/orca>, commit 825c89df):
//! src/renderer/src/assets/main.css. Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.
//! The typeface is Geist, under the SIL Open Font License: see licenses/geist-OFL.txt.

use std::borrow::Cow;
use std::rc::Rc;

use gpui_kit::App;
use gpui_kit::component::{Theme, ThemeConfig};
use serde_json::{Value, json};

const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
];

fn theme(mode: &str, colors: &Value) -> Value {
    json!({
        "name": format!("orcxide {mode}"),
        "mode": mode,
        "font.family": "Geist",
        "font.size": 16,
        "radius": 8,
        "radius.lg": 10,
        "colors": colors,
    })
}

fn light() -> Value {
    theme(
        "light",
        &json!({
            "background": "#ffffff",
            "foreground": "#0a0a0a",
            "border": "#e5e5e5",
            "input.border": "#e5e5e5",
            "ring": "#a1a1a1",
            "muted.background": "#f5f5f5",
            "muted.foreground": "#696969",
            "accent.background": "#f5f5f5",
            "accent.foreground": "#171717",
            "primary.background": "#171717",
            "primary.foreground": "#fafafa",
            "secondary.background": "#f5f5f5",
            "secondary.foreground": "#171717",
            "popover.background": "#ffffff",
            "popover.foreground": "#0a0a0a",
            "sidebar.background": "#f5f5f5",
            "sidebar.foreground": "#0a0a0a",
            "sidebar.accent.background": "#eaeaea",
            "sidebar.accent.foreground": "#171717",
            "sidebar.border": "#e5e5e5",
        }),
    )
}

fn dark() -> Value {
    theme(
        "dark",
        &json!({
            "background": "#0a0a0a",
            "foreground": "#f0f0f0",
            "border": "#ffffff12",
            "input.border": "#ffffff26",
            "ring": "#737373",
            "muted.background": "#262626",
            "muted.foreground": "#acacac",
            "accent.background": "#404040",
            "accent.foreground": "#f0f0f0",
            "primary.background": "#e5e5e5",
            "primary.foreground": "#171717",
            "secondary.background": "#262626",
            "secondary.foreground": "#f0f0f0",
            "popover.background": "#171717",
            "popover.foreground": "#f0f0f0",
            "sidebar.background": "#2a2a2a",
            "sidebar.foreground": "#f0f0f0",
            "sidebar.accent.background": "#353535",
            "sidebar.accent.foreground": "#f0f0f0",
            "sidebar.border": "#ffffff12",
        }),
    )
}

/// Load the typeface and give the light and the dark theme their colors. To be called before one of them is chosen.
///
/// # Errors
///
/// When the typeface cannot be loaded or a theme is not understood.
pub fn install(cx: &mut App) -> Result<(), String> {
    cx.text_system()
        .add_fonts(FONTS.map(Cow::Borrowed).into())
        .map_err(|error| error.to_string())?;
    for said in [light(), dark()] {
        let config: ThemeConfig =
            serde_json::from_value(said).map_err(|error| error.to_string())?;
        Theme::global_mut(cx).apply_config(&Rc::new(config));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::{Theme, ThemeMode};

    #[gpui_kit::test]
    fn each_mode_has_its_own_colors_and_the_typeface(cx: &TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::install(cx).expect("installed");
            let mut seen = Vec::new();
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.font_family.as_ref(), "Geist");
                seen.push((theme.background, theme.sidebar));
            }
            assert_ne!(seen[0], seen[1]);
        });
    }
}
