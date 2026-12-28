// Inline visuals in chats are ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/renderer/src/components/native-chat/media/visuals/NativeChatInlineVisual.tsx
//   src/main/native-chat/conversation-files/native-chat-visuals-delivery.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An agent that orcxide starts is told of a folder to write HTML pages in; a page that its reply names is drawn there
//! by a headless Chromium, and a press on the picture opens the page.

use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{VISUAL_BYTES, Visual, cut_below, visual_document, visual_host_rules};

use crate::i18n::tr;
use crate::launch::Launch;
use crate::workbench::Workbench;

/// The variable that names the folder an agent writes its pages in.
const FOLDER_VARIABLE: &str = "ORCXIDE_CHAT_SCRATCH_DIR";
const SKILL: &str = include_str!("../../../resources/chat-visuals/SKILL.md");
const PLUGIN: &str = include_str!("../../../resources/chat-visuals/plugin.json");
/// The width a page is drawn at, and the most of its height.
const WIDTH: u16 = 720;
const TALLEST: u16 = 4000;
/// The least height, in the pixels of the picture, which has two for each of the page.
const LEAST: u32 = 160;
const PATIENCE: Duration = Duration::from_secs(30);

/// Where the pages are, for those who draw the messages; none while visuals are off.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct Visuals {
    /// The folder of the pages, the one of what was drawn of them, and the one of the plugin.
    root: PathBuf,
    /// The Chromium; the configured or installed one, without this.
    pub(in crate::workbench) browser: Option<PathBuf>,
}

impl Global for Visuals {}

impl Visuals {
    pub(in crate::workbench) const fn new(root: PathBuf) -> Self {
        Self {
            root,
            browser: None,
        }
    }

    pub(in crate::workbench) fn files(&self) -> PathBuf {
        self.root.join("files")
    }

    /// Write the folder and the plugin that tells Claude Code of it.
    fn prepare(&self) -> std::io::Result<PathBuf> {
        fs::create_dir_all(self.files())?;
        let plugin = self.root.join("plugin");
        let skill = plugin.join("skills/orcxide-chat-visuals");
        fs::create_dir_all(plugin.join(".claude-plugin"))?;
        fs::create_dir_all(&skill)?;
        fs::write(plugin.join(".claude-plugin/plugin.json"), PLUGIN)?;
        fs::write(skill.join("SKILL.md"), SKILL)?;
        Ok(plugin)
    }
}

impl Workbench {
    /// Keep the visuals of chats under `root`.
    pub fn set_chat_visuals_directory(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let visuals = Visuals::new(root);
        self.prefs.visuals_files = Some(visuals.files());
        cx.set_global(visuals);
    }

    /// `launch` with what lets its agent show pages, where the agent can learn of it.
    pub(in crate::workbench) fn with_visuals(&self, mut launch: Launch, cx: &App) -> Launch {
        let claude = launch.id == Some("claude") && launch.host.is_none();
        let visuals = cx.try_global::<Visuals>();
        let Some(visuals) = visuals.filter(|_| claude && self.prefs.chat.inline_visuals) else {
            return launch;
        };
        // A chat starts whether or not it can show pages.
        let Ok(plugin) = visuals.prepare() else {
            return launch;
        };
        let end = launch.arguments.iter().position(|a| a == "--");
        let at = end.unwrap_or(launch.arguments.len());
        let words = [
            "--plugin-dir".to_owned(),
            plugin.to_string_lossy().into_owned(),
        ];
        launch.arguments.splice(at..at, words);
        let files = visuals.files().to_string_lossy().into_owned();
        launch.environment.push((FOLDER_VARIABLE.to_owned(), files));
        launch
    }
}

/// The page of the folder, when it is a plain file that is not too large.
fn read(file: &Path) -> Option<String> {
    let found = fs::symlink_metadata(file).ok()?;
    if !found.is_file() || found.len() > VISUAL_BYTES {
        return None;
    }
    let mut html = String::new();
    let opened = fs::File::open(file).ok()?;
    opened.take(VISUAL_BYTES).read_to_string(&mut html).ok()?;
    Some(html)
}

/// What was drawn of a page: the picture, and the document it is of.
#[derive(Debug, Clone)]
struct Drawing {
    picture: PathBuf,
    page: PathBuf,
    /// The width of the picture over its height.
    shape: f32,
}

/// Draw the page `name` with the colors of `tokens`; one that was drawn so before is not drawn again.
fn draw(visuals: &Visuals, name: &str, tokens: &[(&str, String)], dark: bool) -> Option<Drawing> {
    let folder = visuals.files();
    let html = read(&folder.join(name))?;
    let document = visual_document(&html, &folder.to_string_lossy(), tokens, dark);
    let mut hasher = DefaultHasher::new();
    document.hash(&mut hasher);
    let key = format!("{:016x}", hasher.finish());
    let drawn = visuals.root.join("drawn");
    let mut drawing = Drawing {
        picture: drawn.join(format!("{key}.png")),
        page: drawn.join(format!("{key}.html")),
        shape: 0.0,
    };
    if drawing.page.is_file()
        && let Some(shape) = shape(&drawing.picture)
    {
        drawing.shape = shape;
        return Some(drawing);
    }
    fs::create_dir_all(&drawn).ok()?;
    fs::write(&drawing.page, document).ok()?;
    let browser = visuals
        .browser
        .clone()
        .or_else(crate::workbench::file_view::browser)?;
    let (made, profile) = (
        drawn.join(format!("{key}.part.png")),
        drawn.join(format!("profile-{key}")),
    );
    let child = Command::new(browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--hide-scrollbars",
            "--force-device-scale-factor=2",
            "--virtual-time-budget=5000",
        ])
        .arg(format!("--window-size={WIDTH},{TALLEST}"))
        .arg(format!("--host-resolver-rules={}", visual_host_rules()))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--screenshot={}", made.display()))
        .arg(&drawing.page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = child.ok()?;
    let deadline = Instant::now() + PATIENCE;
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let cut = fs::read(&made).ok().and_then(|png| cut_below(&png, LEAST));
    let _ = fs::remove_file(&made);
    let _ = fs::remove_dir_all(&profile);
    fs::write(&drawing.picture, cut?).ok()?;
    drawing.shape = shape(&drawing.picture)?;
    Some(drawing)
}

/// The width of a picture over its height.
fn shape(picture: &Path) -> Option<f32> {
    let (width, height) = image::image_dimensions(picture).ok()?;
    // Sizes of a page, which are far below what a float holds exactly.
    #[allow(clippy::cast_precision_loss)]
    (height > 0).then_some(width as f32 / height as f32)
}

fn css(color: Hsla) -> String {
    let color = Rgba::from(color);
    // Parts of a color, each from 0 to 1.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b),
        byte(color.a)
    )
}

/// The names that a page may style itself with.
fn tokens(cx: &App) -> Vec<(&'static str, String)> {
    let theme = cx.theme();
    let colors = [
        ("--background", theme.background),
        ("--foreground", theme.foreground),
        ("--card", theme.background),
        ("--card-foreground", theme.foreground),
        ("--popover", theme.popover),
        ("--popover-foreground", theme.popover_foreground),
        ("--primary", theme.primary),
        ("--primary-foreground", theme.primary_foreground),
        ("--secondary", theme.secondary),
        ("--secondary-foreground", theme.secondary_foreground),
        ("--muted", theme.muted),
        ("--muted-foreground", theme.muted_foreground),
        ("--accent", theme.accent),
        ("--accent-foreground", theme.accent_foreground),
        ("--destructive", theme.danger),
        ("--destructive-foreground", theme.danger_foreground),
        ("--border", theme.border),
        ("--input", theme.input),
        ("--ring", theme.ring),
        ("--chart-1", theme.chart_1),
        ("--chart-2", theme.chart_2),
        ("--chart-3", theme.chart_3),
        ("--chart-4", theme.chart_4),
        ("--chart-5", theme.chart_5),
    ];
    let mut tokens: Vec<(&str, String)> = colors
        .into_iter()
        .map(|(name, color)| (name, css(color)))
        .collect();
    tokens.extend([
        ("--radius", "6px".to_owned()),
        ("--font-sans", "system-ui, sans-serif".to_owned()),
        ("--font-mono", "ui-monospace, monospace".to_owned()),
    ]);
    tokens
}

/// The page that a message names, as a picture.
#[derive(IntoElement)]
pub(super) struct ShownPage {
    pub(super) key: usize,
    pub(super) visual: Visual,
}

/// What is known of a page: nothing until it was drawn or could not be.
type Known = Option<Option<Drawing>>;

impl RenderOnce for ShownPage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { key, visual } = self;
        let visuals = cx.try_global::<Visuals>().cloned();
        let (colors, dark) = (tokens(cx), cx.theme().mode.is_dark());
        let name = visual.file.clone();
        let id = ElementId::Name(format!("visual-{key}-{name}-{dark}").into());
        let state = window.use_keyed_state(id, cx, move |_, cx| {
            let drawing = cx.background_spawn(async move {
                visuals.and_then(|visuals| draw(&visuals, &name, &colors, dark))
            });
            cx.spawn(async move |state, cx| {
                let drawing = drawing.await;
                let _ = state.update(cx, |known: &mut Known, cx| {
                    *known = Some(drawing);
                    cx.notify();
                });
            })
            .detach();
            None
        });
        let title = visual.title.unwrap_or(visual.file);
        let frame = div().w_full().max_w(px(f32::from(WIDTH)));
        match state.read(cx).clone() {
            None => frame.h_20(),
            Some(None) => frame.text_color(cx.theme().muted_foreground).child(format!(
                "{title}: {}",
                tr("This visual could not be shown.")
            )),
            Some(Some(drawing)) => frame.child(
                div()
                    .id(("visual", key))
                    .debug_selector(move || format!("visual-{key}"))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        if let Ok(address) = url::Url::from_file_path(&drawing.page) {
                            cx.open_url(address.as_str());
                        }
                    })
                    // The picture has two pixels for each of the page: by itself it would be as high as they are,
                    // with the drawing in the middle of empty space.
                    .w_full()
                    .aspect_ratio(drawing.shape)
                    .child(img(drawing.picture).size_full()),
            ),
        }
    }
}
