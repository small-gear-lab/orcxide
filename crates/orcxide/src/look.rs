//! The colors, corners and typeface of the window.
//!
//! The colors are ported from Orca (<https://github.com/stablyai/orca>, commit 825c89df):
//! src/renderer/src/assets/main.css. Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.
//! The typeface is Geist, under the SIL Open Font License: see licenses/geist-OFL.txt.

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeConfig};
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, Element, ElementId, Font, FontFallbacks,
    Global, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, ParentElement as _,
    Pixels, Rgba, SharedString, Styled as _, Window, WindowBackgroundAppearance, div, px, rgb,
};

use crate::config::AppearanceConfig;

/// That the windows are see-through, which is settled when the program starts, as in Orca.
struct SeeThrough;

impl Global for SeeThrough {}

pub fn see_through(cx: &App) -> bool {
    cx.has_global::<SeeThrough>()
}

pub fn make_see_through(cx: &mut App) {
    cx.set_global(SeeThrough);
    clear_root(cx);
}

/// Take away the fill that lies under the whole of a see-through window. A change of theme brings it back.
pub fn clear_root(cx: &mut App) {
    if see_through(cx) {
        Theme::global_mut(cx).tokens.background = gpui_kit::transparent_black().into();
    }
}

/// What a window is made with.
pub fn window_background(cx: &App) -> WindowBackgroundAppearance {
    if see_through(cx) {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

/// `content` over a fill, in a see-through window; as it is in any other, where what is under it is filled already.
pub fn solid(content: impl IntoElement, color: Hsla, cx: &App) -> AnyElement {
    if see_through(cx) {
        div()
            .flex()
            .flex_none()
            .bg(color)
            .child(content)
            .into_any_element()
    } else {
        content.into_any_element()
    }
}
use crate::plugins::{EditorTheme, Mode, PluginTheme};
use crate::status::Status;
use serde_json::{Value, json};

const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
];

/// The faces for Chinese, Japanese and Korean, the one of `locale` first: the same characters are written in other
/// ways in each.
fn sans_of(locale: &str) -> Vec<String> {
    let first = match locale.split(['.', '@']).next().unwrap_or_default() {
        "zh_TW" | "zh_HK" | "zh_MO" => "TC",
        chinese if chinese.starts_with("zh") => "SC",
        korean if korean.starts_with("ko") => "KR",
        _ => "JP",
    };
    let others = ["JP", "SC", "TC", "KR"].iter().filter(|&&o| o != first);
    std::iter::once(&first)
        .chain(others)
        .map(|region| format!("Noto Sans CJK {region}"))
        .collect()
}

/// The typeface of the window. Chinese, Japanese and Korean are drawn with a sans face: left to itself, a heading
/// gets a serif face that happens to have its weight.
pub fn font(cx: &App) -> Font {
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    // Without [`install`], the theme names the font of the system, which is not looked for.
    let family = &cx.theme().font_family;
    let family = if family.starts_with('.') {
        "Geist".into()
    } else {
        family.clone()
    };
    let mut font = gpui_kit::font(family);
    font.fallbacks = Some(FontFallbacks::from_fonts(sans_of(
        locale.as_deref().unwrap_or_default(),
    )));
    font
}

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

/// `theme` with the colors of a plugin in place of its own.
fn recolored(mut theme: Value, plugin: &PluginTheme) -> Value {
    for (name, color) in &plugin.colors {
        theme["colors"][name] = json!(color);
    }
    theme
}

/// Load the typeface and give the light and the dark theme their colors. To be called before one of them is chosen.
///
/// # Errors
///
/// When the typeface cannot be loaded or a theme is not understood.
pub fn install(cx: &mut App, chosen: &[PluginTheme]) -> Result<(), String> {
    cx.text_system()
        .add_fonts(FONTS.map(Cow::Borrowed).into())
        .map_err(|error| error.to_string())?;
    set_colors(cx, chosen)
}

/// The colors of both modes, with those of `chosen` themes of plugins in place of theirs.
pub fn set_colors(cx: &mut App, chosen: &[PluginTheme]) -> Result<(), String> {
    for (mode, said) in [(Mode::Light, light()), (Mode::Dark, dark())] {
        let said = match chosen.iter().find(|theme| theme.mode == mode) {
            Some(theme) => recolored(said, theme),
            None => said,
        };
        let mut config: ThemeConfig =
            serde_json::from_value(said).map_err(|error| error.to_string())?;
        // Without one of its own, a mode keeps the colors of code of the other: light ones in the dark.
        let code = match mode {
            Mode::Light => HighlightTheme::default_light(),
            Mode::Dark => HighlightTheme::default_dark(),
        };
        config.highlight = Some(code.style.clone());
        Theme::global_mut(cx).apply_config(&Rc::new(config));
    }
    Ok(())
}

// The colors of the editor that brings its own, and when the code follows the app, follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/lib/editor/appearance/code-editor-theme.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

/// The theme of the code in each mode where it is not that of the app.
#[derive(Default)]
struct CodeThemes(Vec<(Mode, Theme)>);

impl Global for CodeThemes {}

/// Show the code in `chosen` in place of the colors of the app.
///
/// # Errors
///
/// When a theme is not understood.
pub fn set_code_colors(cx: &mut App, chosen: &[(Mode, EditorTheme)]) -> Result<(), String> {
    let mut themes = Vec::new();
    for (mode, chosen) in chosen {
        let base = match chosen {
            EditorTheme::BuiltIn(base) => *base,
            EditorTheme::Plugin(theme) => theme.mode,
        };
        let (mut said, code) = match base {
            Mode::Light => (light(), HighlightTheme::default_light()),
            Mode::Dark => (dark(), HighlightTheme::default_dark()),
        };
        match chosen {
            EditorTheme::BuiltIn(_) => {
                // Those of Monaco's own `vs` and `vs-dark`, as in Orca.
                let [background, text, muted, border] = match base {
                    Mode::Light => ["#fffffe", "#000000", "#237893", "#c8c8c8"],
                    Mode::Dark => ["#1e1e1e", "#d4d4d4", "#858585", "#454545"],
                };
                said["colors"]["background"] = json!(background);
                said["colors"]["foreground"] = json!(text);
                said["colors"]["muted.foreground"] = json!(muted);
                said["colors"]["border"] = json!(border);
            }
            EditorTheme::Plugin(theme) => said = recolored(said, theme),
        }
        let mut config: ThemeConfig =
            serde_json::from_value(said).map_err(|error| error.to_string())?;
        let mut style = code.style.clone();
        let mut theme = Theme::global(cx).clone();
        config.highlight = Some(style.clone());
        theme.apply_config(&Rc::new(config));
        // The page under the code and the numbers of its lines are of the same theme.
        style.editor_background = Some(theme.colors.background);
        style.editor_foreground = Some(theme.colors.foreground);
        style.editor_line_number = Some(theme.colors.muted_foreground);
        let mut highlight = (*code).clone();
        highlight.style = style;
        theme.highlight_theme = Arc::new(highlight);
        themes.push((*mode, theme));
    }
    cx.set_global(CodeThemes(themes));
    cx.refresh_windows();
    Ok(())
}

/// `child`, which shows code, in the theme of the code.
pub fn code_colored(child: impl IntoElement, cx: &App) -> AnyElement {
    let mode = if cx.theme().mode.is_dark() {
        Mode::Dark
    } else {
        Mode::Light
    };
    let own = cx.try_global::<CodeThemes>();
    let Some((_, own)) = own.and_then(|themes| themes.0.iter().find(|(of, _)| *of == mode)) else {
        return child.into_any_element();
    };
    // The typeface and the sizes stay those of the app.
    let mut theme = Theme::global(cx).clone();
    theme.colors = own.colors;
    theme.tokens = own.tokens;
    theme.highlight_theme = own.highlight_theme.clone();
    let page = div()
        .size_full()
        .bg(theme.colors.background)
        .text_color(theme.colors.foreground)
        .child(child);
    Themed {
        theme,
        child: page.into_any_element(),
    }
    .into_any_element()
}

/// An element that is laid out and painted in a theme of its own.
struct Themed {
    theme: Theme,
    child: AnyElement,
}

impl Themed {
    fn in_it<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        draw: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let app = std::mem::replace(Theme::global_mut(cx), self.theme.clone());
        let drawn = draw(&mut self.child, window, cx);
        *Theme::global_mut(cx) = app;
        drawn
    }
}

impl Element for Themed {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = self.in_it(window, cx, |child, window, cx| {
            child.request_layout(window, cx)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.in_it(window, cx, |child, window, cx| {
            child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.in_it(window, cx, AnyElement::paint);
    }
}

/// Give the window the typeface and the zoom of the settings, in both themes.
pub fn set_interface(cx: &mut App, appearance: &AppearanceConfig) {
    let family = match appearance.font_family.trim() {
        "" => "Geist",
        family => family,
    };
    let family = SharedString::from(family.to_owned());
    cx.set_reduce_motion(appearance.reduce_visual_effects);
    // Every size in rem follows the size of the font, as the zoom of a browser does.
    let size = 16. * 1.2_f32.powf(appearance.ui_zoom);
    Theme::update(cx, |theme| {
        for config in [&mut theme.light_theme, &mut theme.dark_theme] {
            let mut changed = ThemeConfig::clone(config);
            changed.font_family = Some(family.clone());
            changed.font_size = Some(size);
            *config = Rc::new(changed);
        }
        theme.font_family = family.clone();
        theme.font_size = px(size);
    });
}

/// The background of a tinted left sidebar: the tint mixed into the background of the window, as Orca mixes it.
pub fn tinted(tint: orcxide_terminal::Rgb, strength: f32, cx: &App) -> Hsla {
    let under = Rgba::from(cx.theme().background);
    mix(rgb(tint.to_u32()), strength, under).into()
}

/// The color of the text of a chat: the more contrast, the more of `text` over `under`.
// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/native-chat/appearance/native-chat-appearance-style.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
pub fn contrasted(contrast: u16, light: bool, text: Hsla, under: Hsla) -> Hsla {
    mix(
        Rgba::from(text),
        contrast_mix(contrast, light) / 100.0,
        Rgba::from(under),
    )
    .into()
}

/// The percentage of the text's color in that of the chat: 88 at a contrast of 100.
fn contrast_mix(contrast: u16, light: bool) -> f32 {
    let value = f32::from(contrast.clamp(50, 150));
    let lowest = if light { 64.0 } else { 56.0 };
    if value < 100.0 {
        88.0 - (100.0 - value) * (88.0 - lowest) / 50.0
    } else {
        88.0 + (value - 100.0) * 12.0 / 50.0
    }
}

/// `over` of one color and the rest of another, as `color-mix(in srgb, …)` does.
fn mix(color: Rgba, over: f32, under: Rgba) -> Rgba {
    let part = |a: f32, b: f32| a.mul_add(over, b * (1.0 - over));
    Rgba {
        r: part(color.r, under.r),
        g: part(color.g, under.g),
        b: part(color.b, under.b),
        a: 1.0,
    }
}

/// The color of a file with this status of git.
pub fn git_color(status: char, cx: &App) -> Hsla {
    let (light, dark) = match status {
        'A' => (0x0058_7c0c, 0x0081_b88b),
        'D' => (0x00ad_0707, 0x00c7_4e39),
        'R' | 'C' => (0x0000_7acc, 0x0073_c991),
        '?' | 'U' => (0x0000_7100, 0x0073_c991),
        _ => (0x0089_5503, 0x00e2_c08d),
    };
    rgb(if cx.theme().mode.is_dark() {
        dark
    } else {
        light
    })
    .into()
}

/// The picture of what an agent is doing.
/// The setting "New agent loader", for what draws an agent at work.
struct DotsLoader(bool);

impl gpui_kit::Global for DotsLoader {}

pub fn set_dots_loader(cx: &mut App, on: bool) {
    cx.set_global(DotsLoader(on));
}

/// The frames of the loader, a braille cell each: bit n is dot n+1, 1-3 down the left column and 4-6 down the right.
const BRAILLE: [u8; 10] = [0x0b, 0x19, 0x39, 0x38, 0x3c, 0x34, 0x26, 0x27, 0x07, 0x0f];
/// Ten cells and the ten steps between them, on a clock of 12 a second.
const LOADER_CYCLE: std::time::Duration = std::time::Duration::from_millis(1667);

/// The dots of one of the twenty steps: how strongly each of the six is lit. A step between two cells lights the
/// dots that change by half.
pub fn loader_dots(step: usize) -> [f32; 6] {
    let now = BRAILLE[step / 2 % BRAILLE.len()];
    let next = BRAILLE[(step / 2 + 1) % BRAILLE.len()];
    std::array::from_fn(|dot| {
        let lit = |cell: u8| cell & (1 << dot) != 0;
        match (step.is_multiple_of(2), lit(now), lit(next)) {
            (true, on, _) => f32::from(u8::from(on)),
            (false, true, true) => 1.,
            (false, false, false) => 0.,
            (false, ..) => 0.5,
        }
    })
}

/// The mark of a status, moving for an agent at work when "New agent loader" is on.
pub fn status_mark(status: Status, cx: &App) -> AnyElement {
    let dots = status == Status::Working && cx.try_global::<DotsLoader>().is_some_and(|on| on.0);
    if !dots {
        return status_icon(status, cx).into_any_element();
    }
    let color = git_color('M', cx);
    div()
        .size_3()
        .flex_none()
        .relative()
        .with_animation(
            "agent-loader",
            Animation::new(LOADER_CYCLE).repeat(),
            move |cell, at| {
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let step = (at * 20.) as usize % 20;
                (0..6u8)
                    .zip(loader_dots(step))
                    .fold(cell, |cell, (dot, lit)| {
                        cell.child(
                            div()
                                .absolute()
                                .left(px(if dot < 3 { 3. } else { 7. }))
                                .top(px(f32::from(dot % 3).mul_add(3.3, 1.7)))
                                .size(px(2.))
                                .rounded_full()
                                .bg(color.opacity(lit)),
                        )
                    })
            },
        )
        .into_any_element()
}

/// The mark of a background task that is monitored, which is not the mark of an agent that works.
fn monitoring_icon(cx: &App) -> Icon {
    Icon::new(IconName::Activity).text_color(git_color('M', cx))
}

/// [`status_mark`] of the agent that writes to `status_file`, which may only be monitoring.
pub fn work_mark(status: Status, status_file: Option<&std::path::Path>, cx: &App) -> AnyElement {
    match crate::monitoring::while_working(status, status_file) {
        Some(_) => monitoring_icon(cx).size_3().into_any_element(),
        None => status_mark(status, cx),
    }
}

/// [`status_icon`] of the agent that writes to `status_file`, which may only be monitoring.
pub fn work_icon(status: Status, status_file: Option<&std::path::Path>, cx: &App) -> Icon {
    match crate::monitoring::while_working(status, status_file) {
        Some(_) => monitoring_icon(cx),
        None => status_icon(status, cx),
    }
}

pub fn status_icon(status: Status, cx: &App) -> Icon {
    let (icon, color) = match status {
        Status::Running => (IconName::Circle, cx.theme().muted_foreground),
        Status::Done => (IconName::CircleCheck, git_color('A', cx)),
        Status::Working => (IconName::LoaderCircle, git_color('M', cx)),
        Status::Failed => (IconName::CircleX, git_color('D', cx)),
        Status::Waiting => (IconName::CircleQuestionMark, git_color('R', cx)),
    };
    Icon::new(icon).size_3p5().flex_none().text_color(color)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_loader_steps_through_braille_cells_and_the_halves_between() {
        // The first cell is ⠋, and the step to ⠙ half lights the two dots that change.
        assert_eq!(super::loader_dots(0), [1., 1., 0., 1., 0., 0.]);
        assert_eq!(super::loader_dots(1), [1., 0.5, 0., 1., 0.5, 0.]);
        assert_eq!(super::loader_dots(19), super::loader_dots(39));
    }
    #[gpui_kit::test]
    fn the_code_is_drawn_in_its_own_theme_and_the_app_keeps_its_own(cx: &gpui_kit::TestAppContext) {
        use gpui_kit::component::{ActiveTheme as _, Theme};
        cx.update(|cx| {
            gpui_kit::component::init(cx);
            super::set_colors(cx, &[]).expect("colors");
            let app = cx.theme().colors.background;
            let chosen = [(
                super::Mode::Light,
                super::EditorTheme::BuiltIn(super::Mode::Dark),
            )];
            super::set_code_colors(cx, &chosen).expect("colors of code");
            assert_eq!(cx.theme().colors.background, app);
            let own = &cx.global::<super::CodeThemes>().0[0].1;
            assert_eq!(own.colors.background, gpui_kit::rgb(0x001e_1e1e).into());
            assert_eq!(
                own.highlight_theme.style.editor_background,
                Some(own.colors.background)
            );
            assert_ne!(Theme::global(cx).colors.background, own.colors.background);
        });
    }

    #[test]
    fn contrast_moves_the_text_between_the_background_and_its_own_color() {
        let of = |contrast, light| super::contrast_mix(contrast, light).to_bits();
        assert_eq!(of(100, false), 88_f32.to_bits());
        assert_eq!(of(150, false), 100_f32.to_bits());
        assert_eq!(of(50, false), 56_f32.to_bits());
        assert_eq!(of(50, true), 64_f32.to_bits());
        assert_eq!(of(20, true), 64_f32.to_bits());
    }

    use gpui_kit::TestAppContext;
    use gpui_kit::component::{Theme, ThemeMode};

    #[test]
    fn a_tint_is_mixed_into_the_background_by_its_strength() {
        let mixed = super::mix(gpui_kit::rgb(0x00ff_0000), 0.25, gpui_kit::rgb(0x0000_00ff));
        assert!((mixed.r - 0.25).abs() < 1e-6 && (mixed.b - 0.75).abs() < 1e-6);
    }

    #[test]
    fn the_colors_of_a_plugin_stand_in_place_of_those_of_the_theme() {
        let colors = [("background".to_owned(), "#123456".to_owned())];
        let plugin = super::PluginTheme {
            name: "sea".to_owned(),
            mode: super::Mode::Dark,
            colors: colors.into_iter().collect(),
        };
        let theme = super::recolored(super::dark(), &plugin);
        assert_eq!(theme["colors"]["background"], "#123456");
        assert_eq!(theme["colors"]["foreground"], "#f0f0f0");
    }

    #[test]
    fn the_sans_face_of_the_locale_comes_first() {
        let first = |locale| super::sans_of(locale)[0].clone();
        assert_eq!(first("zh_TW.UTF-8"), "Noto Sans CJK TC");
        assert_eq!(first("zh_CN.UTF-8"), "Noto Sans CJK SC");
        assert_eq!(first("ko_KR"), "Noto Sans CJK KR");
        assert_eq!(first("en_US.UTF-8"), "Noto Sans CJK JP");
        assert_eq!(super::sans_of("ko").len(), 4);
    }

    #[gpui_kit::test]
    fn each_mode_has_its_own_colors_and_the_typeface(cx: &TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::install(cx, &[]).expect("installed");
            let mut seen = Vec::new();
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                Theme::change(mode, None, cx);
                let theme = Theme::global(cx);
                assert_eq!(theme.font_family.as_ref(), "Geist");
                seen.push((theme.background, theme.sidebar));
                assert_eq!(theme.highlight_theme.appearance, mode);
            }
            assert_ne!(seen[0], seen[1]);
        });
    }

    #[gpui_kit::test]
    fn a_see_through_window_fills_terminals_with_their_own_colour(cx: &gpui_kit::TestAppContext) {
        cx.update(|cx| {
            use gpui_kit::component::ActiveTheme as _;

            gpui_kit::init(cx);
            let settings = crate::config::TerminalConfig {
                background_opacity: 0.5,
                ..Default::default()
            };
            assert_eq!(
                super::window_background(cx),
                gpui_kit::WindowBackgroundAppearance::Opaque
            );

            super::make_see_through(cx);
            let shown = crate::terminal_view::shown_palette(&settings, cx).background();
            assert_eq!(
                cx.theme().tokens.background.background,
                gpui_kit::transparent_black().into()
            );
            assert_eq!(
                super::window_background(cx),
                gpui_kit::WindowBackgroundAppearance::Transparent
            );
            let scheme = crate::terminal_view::scheme(cx);
            assert_eq!(shown, settings.palette(scheme).background());
        });
    }
}
