// Inline visuals in chats are ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/renderer/src/components/native-chat/media/visuals/NativeChatInlineVisual.tsx
//   src/renderer/src/components/native-chat/media/visuals/NativeChatVisualFrame.tsx
//   src/main/native-chat/conversation-files/native-chat-visuals-delivery.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An agent that orcxide starts is told of a folder to write HTML pages in; a page that its reply names runs there, in
//! a headless Chromium of orcxide's own: it can be clicked, typed into and scrolled, and reaches neither the network
//! nor this computer.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::*;
use orcxide_core::{
    Height, HeightGovernor, LEAST_HEIGHT, ShownVisual, VISUAL_BYTES, Visual, VisualLabels,
    VisualSaid, read_visual_message, visual_document, visual_theme_script,
};

use crate::browser::Key;
use crate::browser::visual::{Do, Heard, Mouse, Open, Page};
use crate::i18n::tr;
use crate::launch::Launch;
use crate::workbench::Workbench;
use crate::workbench::browser::page_key;

/// The variable that names the folder an agent writes its pages in.
const FOLDER_VARIABLE: &str = "ORCXIDE_CHAT_SCRATCH_DIR";
const SKILL: &str = include_str!("../../../resources/chat-visuals/SKILL.md");
const PLUGIN: &str = include_str!("../../../resources/chat-visuals/plugin.json");
/// The height that is kept for a page before it says its own.
const RESERVED: u32 = 160;
/// How many pages go on at once.
const PAGES: usize = 16;
/// What the person did this long ago still counts as theirs, for a link; a page opens one in that time.
const GESTURE: Duration = Duration::from_secs(5);
/// The space between the card and the page.
const PADDING: Pixels = px(12.);
/// How far a notch of a wheel scrolls, per line that it says.
const LINE: Pixels = px(40.);

/// The page that a visual's "Open in new tab" asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Action)]
#[action(namespace = workbench, no_json)]
pub(in crate::workbench) struct OpenVisual(pub(in crate::workbench) String);

/// The pages that run, by the message and file that each is of.
type Pages = Rc<RefCell<Vec<(String, Entity<View>)>>>;

/// Where the pages are, for those who draw the messages; none while visuals are off.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct Visuals {
    /// The folder of the pages, the one of what was drawn of them, and the one of the plugin.
    root: PathBuf,
    /// The Chromium; the configured or installed one, without this.
    pub(in crate::workbench) browser: Option<PathBuf>,
    /// The pages that are shown, the oldest first: each goes on while it is here, also when it is scrolled away.
    pub(in crate::workbench) pages: Pages,
}

impl Global for Visuals {}

impl Visuals {
    pub(in crate::workbench) fn new(root: PathBuf) -> Self {
        Self {
            root,
            browser: None,
            pages: Rc::default(),
        }
    }

    /// The profile of the browser that draws the previews of pages, which reaches nothing.
    pub(in crate::workbench) fn preview_profile(&self) -> PathBuf {
        self.root.join("preview")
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

/// Random words that a page can't guess.
fn words() -> Option<String> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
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

/// The modifiers as the browser counts them.
fn held(modifiers: Modifiers) -> u32 {
    u32::from(modifiers.alt)
        + 2 * u32::from(modifiers.control)
        + 4 * u32::from(modifiers.platform)
        + 8 * u32::from(modifiers.shift)
}

/// One character that a key typed, told to the page as a key so that it hears it.
fn typed(text: &str) -> Option<Key> {
    let mut characters = text.chars();
    let (first, None) = (characters.next().filter(char::is_ascii)?, characters.next()) else {
        return None;
    };
    let code = if first.is_ascii_alphanumeric() {
        u32::from(first.to_ascii_uppercase())
    } else {
        u32::from(first == ' ') * 32
    };
    Some(Key {
        name: text.to_owned(),
        code,
        text: Some(text.to_owned()),
        modifiers: 0,
    })
}

/// A page that runs.
struct Running {
    page: Option<Page>,
    channel: String,
    host: PathBuf,
    only_links: Option<BTreeSet<String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Left behind, it is only room taken.
        let _ = fs::remove_file(&self.host);
    }
}

enum Phase {
    /// Not seen yet.
    Waiting,
    Running(Box<Running>),
    Unavailable,
}

/// One visual of a chat, for as long as it is kept.
pub(in crate::workbench) struct View {
    visuals: Visuals,
    key: usize,
    file: String,
    title: String,
    focus: FocusHandle,
    phase: Phase,
    frame: Option<Arc<RenderImage>>,
    /// Whether the browser waits to hear that the frame was drawn.
    unseen: Cell<bool>,
    height: u32,
    governor: HeightGovernor,
    /// Where the page was drawn last.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The width the page was given.
    width: u32,
    theme: String,
    pressed: Option<Instant>,
    linked: Option<Instant>,
    copied: Option<Instant>,
    wheeled: (Point<Pixels>, Modifiers),
    /// The wheel that the page could not use is on its way to the chat.
    passing: bool,
}

impl View {
    #[cfg(test)]
    pub(in crate::workbench) const fn unavailable(&self) -> bool {
        matches!(self.phase, Phase::Unavailable)
    }

    fn new(visuals: Visuals, key: usize, visual: &Visual, cx: &Context<Self>) -> Self {
        let there = read(&visuals.files().join(&visual.file)).is_some();
        Self {
            visuals,
            key,
            file: visual.file.clone(),
            title: visual.title.clone().unwrap_or_else(|| visual.file.clone()),
            focus: cx.focus_handle(),
            phase: if there {
                Phase::Waiting
            } else {
                Phase::Unavailable
            },
            frame: None,
            unseen: Cell::default(),
            height: RESERVED,
            governor: HeightGovernor::default(),
            bounds: Rc::default(),
            width: 0,
            theme: String::new(),
            pressed: None,
            linked: None,
            copied: None,
            wheeled: Default::default(),
            passing: false,
        }
    }

    /// Run the page, `width` wide.
    fn start(&mut self, width: u32, window: &Window, cx: &Context<Self>) {
        let (tokens, dark) = (tokens(cx), cx.theme().mode.is_dark());
        let folder = self.visuals.files();
        let made = read(&folder.join(&self.file)).zip(words().zip(words()));
        let Some((html, (channel, nonce))) = made else {
            self.phase = Phase::Unavailable;
            return;
        };
        let document = visual_document(&ShownVisual {
            html: &html,
            folder: &folder,
            tokens: &tokens,
            dark,
            channel: &channel,
            nonce: &nonce,
            labels: VisualLabels {
                not_found: tr("Image not found"),
                not_an_image: tr("Not an image file"),
                too_large: tr("Image too large"),
                unavailable: tr("Image unavailable"),
            },
        });
        let drawn = self.visuals.root.join("drawn");
        let host = drawn.join(format!("{channel}.html"));
        if fs::create_dir_all(&drawn)
            .and_then(|()| fs::write(&host, document.host))
            .is_err()
        {
            self.phase = Phase::Unavailable;
            return;
        }
        let scale = window.scale_factor();
        let program = self
            .visuals
            .browser
            .clone()
            .or_else(crate::workbench::file_view::browser);
        let (tell, heard) = async_channel::unbounded();
        let open = Open {
            profile: self.visuals.root.join("browser"),
            program,
            host: host.clone(),
            size: (width, self.height, scale),
        };
        self.width = width;
        self.theme = visual_theme_script(&tokens, dark, &channel);
        self.phase = Phase::Running(Box::new(Running {
            page: Some(Page::open(open, tell)),
            channel,
            host,
            only_links: document.only_links,
        }));
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(heard) = heard.recv().await {
                let told = this.update_in(cx, |this, window, cx| this.heard(heard, window, cx));
                if told.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn tell(&self, what: Do) {
        if let Phase::Running(running) = &self.phase
            && let Some(page) = &running.page
        {
            page.tell(what);
        }
    }

    fn heard(&mut self, heard: Heard, window: &mut Window, cx: &mut Context<Self>) {
        match heard {
            Heard::Picture(pixels) => {
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
                if let Some(old) = self.frame.replace(image) {
                    cx.drop_image(old, Some(window));
                }
                self.unseen.set(true);
            }
            Heard::Said(text) => {
                let Phase::Running(running) = &self.phase else {
                    return;
                };
                let Some(said) = read_visual_message(&text, &running.channel) else {
                    return;
                };
                self.said(said, window, cx);
            }
            Heard::Lost => self.phase = Phase::Unavailable,
        }
        cx.notify();
    }

    fn said(&mut self, said: VisualSaid, window: &Window, cx: &mut Context<Self>) {
        let recent = |at: Option<Instant>| at.is_some_and(|at| at.elapsed() < GESTURE);
        match said {
            VisualSaid::Size(height) => self.resize(height, cx),
            VisualSaid::Link(url) => {
                let Phase::Running(running) = &self.phase else {
                    return;
                };
                // Only what was just pressed, in the page that has the keyboard, and one link for it.
                let written = running.only_links.as_ref().is_none_or(|l| l.contains(&url));
                if written
                    && self.focus.is_focused(window)
                    && recent(self.pressed)
                    && !recent(self.linked)
                {
                    self.linked = Some(Instant::now());
                    cx.open_url(&url);
                }
            }
            VisualSaid::Copy(text) => {
                // A page can't set the clipboard by itself.
                if recent(self.copied.take()) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            VisualSaid::Wheel(down) => {
                let (position, modifiers) = self.wheeled;
                // Lengths of a page, far below what a float holds exactly.
                #[allow(clippy::cast_possible_truncation)]
                let down = down as f32;
                let wheel = ScrollEvent {
                    position,
                    modifiers,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-down))),
                    ..Default::default()
                };
                self.passing = true;
                let this = cx.entity();
                window.defer(cx, move |window, cx| {
                    window.dispatch_event(PlatformInput::Scroll(wheel), cx);
                    this.update(cx, |this, _| this.passing = false);
                });
            }
            VisualSaid::Press => {}
            VisualSaid::Retired => {
                self.phase = Phase::Unavailable;
            }
        }
    }

    fn resize(&mut self, reported: f64, cx: &Context<Self>) {
        match self.governor.decide(reported, Instant::now()) {
            Height::Apply(height) => {
                self.height = height.max(LEAST_HEIGHT);
                self.tell(Do::Size {
                    width: self.width,
                    height: self.height,
                });
            }
            Height::Defer(wait) => {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.resize(reported, cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            Height::Ignore => {}
        }
    }

    /// The page was drawn at `bounds`: it starts once it is seen, and follows the width.
    fn placed(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) {
        // A width in whole pixels of a page, far below the range of the type.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let width = f32::from(bounds.size.width).round() as u32;
        if width == 0 {
            return;
        }
        match &self.phase {
            Phase::Waiting => {
                self.start(width, window, cx);
                cx.notify();
            }
            Phase::Running(_) => {
                if self.width != width {
                    self.width = width;
                    self.tell(Do::Size {
                        width,
                        height: self.height,
                    });
                }
            }
            Phase::Unavailable => {}
        }
    }

    /// Where a point of the window is on the page.
    fn on_page(&self, at: Point<Pixels>) -> (f32, f32) {
        let at = at - self.bounds.get().origin;
        (f32::from(at.x), f32::from(at.y))
    }

    fn mouse(&self, kind: Mouse, at: Point<Pixels>, count: usize, modifiers: Modifiers) {
        let (x, y) = self.on_page(at);
        self.tell(Do::Mouse {
            kind,
            x,
            y,
            count,
            modifiers: held(modifiers),
        });
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if self.passing || !matches!(self.phase, Phase::Running(_)) {
            return;
        }
        cx.stop_propagation();
        self.wheeled = (event.position, event.modifiers);
        let by = event.delta.pixel_delta(LINE);
        let (x, y) = self.on_page(event.position);
        self.tell(Do::Wheel {
            x,
            y,
            right: -f32::from(by.x),
            down: -f32::from(by.y),
            modifiers: held(event.modifiers),
        });
    }

    fn key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) {
        let held = stroke.modifiers;
        if held.control && stroke.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.tell(Do::Text(text));
            }
            cx.stop_propagation();
            return;
        }
        // What types text comes from the input method.
        let types = !held.control && !held.alt && !held.platform;
        if types
            && stroke
                .key_char
                .as_ref()
                .is_some_and(|c| !c.chars().any(char::is_control))
        {
            return;
        }
        if held.control && matches!(stroke.key.as_str(), "c" | "x") {
            self.copied = Some(Instant::now());
        }
        if let Some(key) = page_key(stroke) {
            self.tell(Do::Key(key));
            cx.stop_propagation();
        }
    }

    /// The page, which takes what is done to it.
    fn body(&self, cx: &Context<Self>) -> Stateful<Div> {
        let (key, seen) = (self.key, self.bounds.clone());
        let this = cx.entity();
        let place = canvas(
            move |bounds, window, cx| {
                seen.set(bounds);
                if bounds.intersects(&window.content_mask().bounds) {
                    window.defer(cx, move |window, cx| {
                        this.update(cx, |this, cx| this.placed(bounds, window, cx));
                    });
                }
            },
            {
                let (focus, this) = (self.focus.clone(), cx.entity());
                move |bounds, (), window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, this), cx);
                }
            },
        )
        .absolute()
        .size_full();
        let visible = self.bounds.get();
        if visible.size.width > px(0.) && self.unseen.replace(false) {
            self.tell(Do::Drawn);
        }
        let frame = self.frame.clone().map(|frame| img(frame).size_full());
        let loading = (frame.is_none()).then(|| {
            div()
                .size_full()
                .rounded_md()
                .bg(cx.theme().muted)
                .text_color(cx.theme().muted_foreground)
                .text_xs()
                .child(tr("Loading visualization"))
        });
        div()
            .id(("visual", key))
            .debug_selector(move || format!("visual-{key}"))
            .relative()
            .w_full()
            // Lengths of a page, far below what a float holds exactly.
            .h(px(f32::from(
                u16::try_from(self.height).unwrap_or(u16::MAX),
            )))
            .track_focus(&self.focus)
            .children(frame)
            .children(loading)
            .child(place)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.key(&event.keystroke, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    cx.stop_propagation();
                    this.pressed = Some(Instant::now());
                    this.mouse(
                        Mouse::Press,
                        event.position,
                        event.click_count,
                        event.modifiers,
                    );
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, _| {
                    this.pressed = Some(Instant::now());
                    this.mouse(
                        Mouse::Release,
                        event.position,
                        event.click_count,
                        event.modifiers,
                    );
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| {
                let held = event.pressed_button == Some(MouseButton::Left);
                this.mouse(Mouse::Move(held), event.position, 0, event.modifiers);
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.wheel(event, cx);
            }))
    }
}

impl EntityInputHandler for View {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        if let Some(key) = typed(text) {
            self.tell(Do::Key(key));
        } else if !text.is_empty() {
            self.tell(Do::Text(text.to_owned()));
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        _: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.phase, Phase::Unavailable) {
            return div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Visualization unavailable"));
        }
        // The theme of the window reaches the page in place.
        if let Phase::Running(running) = &self.phase {
            let dark = cx.theme().mode.is_dark();
            let theme = visual_theme_script(&tokens(cx), dark, &running.channel);
            if theme != self.theme {
                self.theme.clone_from(&theme);
                self.tell(Do::Script(theme));
            }
        }
        let file = self.visuals.files().join(&self.file);
        let open = Button::new(("visual-open", self.key))
            .icon(IconName::ExternalLink)
            .ghost()
            .xsmall()
            .tooltip(tr("Open in new tab"))
            .on_click(move |_, window, cx| {
                if let Some(path) = file.to_str() {
                    window.dispatch_action(Box::new(OpenVisual(path.to_owned())), cx);
                }
            });
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .h_9()
            .pl_3()
            .pr_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.title.clone()),
            )
            .child(open);
        // Above the frame, not over it: the page has every pixel of its box.
        div()
            .w_full()
            .overflow_hidden()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(header)
            .child(div().p(PADDING).child(self.body(cx)))
    }
}

/// The page that a message names.
#[derive(IntoElement)]
pub(super) struct ShownPage {
    pub(super) key: usize,
    pub(super) visual: Visual,
}

impl RenderOnce for ShownPage {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { key, visual } = self;
        let frame = div().w_full();
        let Some(visuals) = cx.try_global::<Visuals>().cloned() else {
            return frame;
        };
        let id = format!("{key}-{}", visual.file);
        let kept = visuals
            .pages
            .borrow()
            .iter()
            .find(|(own, _)| *own == id)
            .map(|(_, view)| view.clone());
        let view = kept.unwrap_or_else(|| {
            let of = visuals.clone();
            let view = cx.new(|cx| View::new(of, key, &visual, cx));
            let mut pages = visuals.pages.borrow_mut();
            if pages.len() >= PAGES {
                pages.remove(0);
            }
            pages.push((id, view.clone()));
            view
        });
        frame.child(view)
    }
}
