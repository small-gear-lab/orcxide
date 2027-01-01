// The floating terminal follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/floating-terminal/FloatingTerminalPanel.tsx
//   src/renderer/src/components/floating-terminal/FloatingTerminalWindowControls.tsx
//   src/renderer/src/components/floating-terminal/geometry/floating-terminal-panel-bounds.ts
//   src/renderer/src/components/floating-terminal/trigger/FloatingTerminalToggleButton.tsx
// and, for its notes, its browser and what it shows without a tab, at commit ac959917b:
//   src/renderer/src/components/floating-terminal/FloatingTerminalEmptyState.tsx
//   src/renderer/src/components/floating-terminal/workspace/use-floating-terminal-create-actions.ts
//   src/renderer/src/components/floating-terminal/workspace/open-document-in-floating-workspace.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A terminal that is shown over any workspace: a panel with tabs of its own, of terminals, Markdown notes and the
//! browser, which keep running while it is hidden.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use super::tours::TourTarget;
use super::{ClosePane, CloseTab, NewTab, ToggleFloatingTerminal, Workbench};
use crate::backend::Missing;
use crate::config::{FloatingConfig, FloatingTrigger};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::saved::{SavedFile, SavedFloating, Untitled};
use orcxide_core::templates::new_markdown;

/// What the files and the pages of the panel are of, as Orca's id of its floating workspace.
pub const FLOATING: &str = "global-floating-terminal";

const WIDTH: f32 = 920.;
const HEIGHT: f32 = 560.;
const MIN_WIDTH: f32 = 420.;
const MIN_HEIGHT: f32 = 280.;
const MAXIMIZED_MARGIN: f32 = 12.;
const MAXIMIZED_BOTTOM: f32 = 36.;
const TOP: f32 = 36.;
const RIGHT: f32 = 24.;
const BOTTOM: f32 = 84.;
const EDGE: f32 = 8.;

/// Where the panel is, from the lower right corner of the window, which it stays by when the window changes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    right: f32,
    bottom: f32,
    width: f32,
    height: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            right: RIGHT,
            bottom: BOTTOM,
            width: WIDTH,
            height: HEIGHT,
        }
    }
}

impl Place {
    /// Inside a window of this size, and not smaller than it can be.
    fn within(self, window: (f32, f32)) -> Self {
        let width = self.width.min(EDGE.mul_add(-2., window.0)).max(MIN_WIDTH);
        let height = self.height.min(window.1 - TOP - EDGE).max(MIN_HEIGHT);
        let at = |from: f32, most: f32| from.min(most).max(EDGE);
        Self {
            right: at(self.right, window.0 - width - EDGE),
            bottom: at(self.bottom, window.1 - height - TOP),
            width,
            height,
        }
    }

    /// Moved, or with an edge or a corner held made larger or smaller, by how far the mouse went.
    fn dragged(self, what: Grip, (x, y): (f32, f32), window: (f32, f32)) -> Self {
        let Grip::Edge { across, down } = what else {
            let moved = Self {
                right: self.right - x,
                bottom: self.bottom - y,
                ..self
            };
            return moved.within(window);
        };
        let mut next = self;
        match across {
            -1 => next.width = self.width - x,
            1 => {
                next.width = (self.width + x).max(MIN_WIDTH);
                next.right = self.right - (next.width - self.width);
            }
            _ => {}
        }
        match down {
            -1 => next.height = self.height - y,
            1 => {
                next.height = (self.height + y).max(MIN_HEIGHT);
                next.bottom = self.bottom - (next.height - self.height);
            }
            _ => {}
        }
        next.within(window)
    }
}

/// What of the panel the mouse holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    /// Its title bar.
    Move,
    /// An edge or a corner: -1 for the left or the upper side, 1 for the right or the lower, 0 for neither.
    Edge { across: i8, down: i8 },
}

/// The edges and corners that resize the panel, as in Orca: the corners over the ends of the edges.
const EDGES: [(i8, i8); 8] = [
    (0, -1),
    (0, 1),
    (-1, 0),
    (1, 0),
    (-1, -1),
    (1, -1),
    (-1, 1),
    (1, 1),
];

#[derive(Clone, Copy)]
struct Drag {
    what: Grip,
    from: (f32, f32),
    place: Place,
}

#[derive(Default)]
pub(super) struct Floating {
    pub(super) config: FloatingConfig,
    pub(super) open: bool,
    pub(super) maximized: bool,
    /// Its tabs: the panes of terminals, the files of notes, and the browser.
    tabs: Vec<Id>,
    current: usize,
    /// The tab that is the browser.
    browser: Option<Id>,
    /// The panel was pressed last: the keys of files are about its note.
    focused: bool,
    place: Place,
    drag: Option<Drag>,
}

/// Where the terminals of the panel start.
pub fn start_directory(config: &FloatingConfig) -> PathBuf {
    super::expanded(match config.directory.trim() {
        "" | "~" => "~/",
        directory => directory,
    })
}

fn pair(point: Point<Pixels>) -> (f32, f32) {
    (point.x.into(), point.y.into())
}

impl Floating {
    pub(super) fn set(&mut self, config: FloatingConfig) {
        self.open &= config.enabled;
        self.config = config;
    }

    /// Whether the panel was pressed last and is open, so that the keys are its own.
    pub(super) const fn has_keys(&self) -> bool {
        self.config.enabled && self.open && self.focused
    }

    /// Something of the window under it was asked for, which has the keys now.
    pub(super) const fn blur(&mut self) {
        self.focused = false;
    }

    /// The tab that is shown.
    fn shown(&self) -> Option<Id> {
        self.tabs.get(self.current).copied()
    }

    /// Take tabs away, keeping the one that is shown where it stays.
    fn take(&mut self, gone: &[Id]) {
        let before = self.tabs.iter().take(self.current);
        self.current -= before.filter(|id| gone.contains(id)).count();
        self.tabs.retain(|id| !gone.contains(id));
        self.current = self.current.min(self.tabs.len().saturating_sub(1));
        self.browser = self.browser.filter(|id| !gone.contains(id));
    }

    /// What is remembered of it; `session` gives the session of a pane, `note` the file of a tab.
    pub(super) fn saved(
        &self,
        session: impl Fn(Id) -> Option<Id>,
        note: impl Fn(Id) -> Option<SavedFile>,
    ) -> Option<SavedFloating> {
        let sessions: Vec<Id> = self.tabs.iter().filter_map(|&pane| session(pane)).collect();
        let notes: Vec<(usize, SavedFile)> = (0..)
            .zip(&self.tabs)
            .filter_map(|(at, &id)| Some((at, note(id)?)))
            .collect();
        let browser = self.tabs.iter().position(|id| Some(*id) == self.browser);
        #[expect(clippy::cast_possible_truncation, reason = "whole pixels of a window")]
        let whole = |of: f32| of.round() as i32;
        let place = self.place;
        (!sessions.is_empty() || !notes.is_empty() || browser.is_some()).then(|| SavedFloating {
            sessions,
            notes,
            browser,
            current: self.current,
            open: self.open,
            maximized: self.maximized,
            place: [place.right, place.bottom, place.width, place.height].map(whole),
        })
    }
}

impl Workbench {
    pub(super) fn floating_actions(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &ToggleFloatingTerminal, window, cx| {
            // While it is off the keys are those of the terminal.
            if this.prefs.floating.config.enabled {
                this.toggle_floating(window, cx);
            } else {
                cx.propagate();
            }
        }))
    }

    pub(super) fn toggle_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What the offer to set orchestration up goes by.
        self.look_for_skills();
        let floating = &mut self.prefs.floating;
        floating.open = !floating.open;
        floating.drag = None;
        floating.focused = floating.open;
        let browser = floating
            .shown()
            .is_some_and(|id| Some(id) == floating.browser);
        let open = floating.open;
        // The one browser goes to where it is now seen.
        if browser {
            self.turn_the_browser(window, cx);
        }
        if open {
            self.focus_floating(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        self.remember();
        cx.notify();
    }

    pub(super) fn floating_shell(&self) -> SpawnOptions {
        SpawnOptions {
            command: self.local_shell(),
            working_directory: Some(start_directory(&self.prefs.floating.config))
                .filter(|d| d.is_dir()),
            environment: Vec::new(),
        }
    }

    /// Take a terminal of the daemon that the command line started as a tab, without showing the panel or taking
    /// the keys.
    pub(super) fn float_session(
        &mut self,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(opened) = self.backend.attach(session) else {
            return;
        };
        let pane = self.add_pane(Ok(opened), Some(session), window, cx);
        self.prefs.floating.tabs.push(pane);
        self.remember();
        cx.notify();
    }

    fn new_floating_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.open_pane(self.floating_shell(), None, window, cx);
        self.add_floating(pane, window, cx);
    }

    /// Put a tab at the end and show it.
    fn add_floating(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.floating.tabs.push(id);
        self.select_floating(self.prefs.floating.tabs.len() - 1, window, cx);
    }

    fn select_floating(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let floating = &mut self.prefs.floating;
        let had = floating
            .shown()
            .is_some_and(|id| Some(id) == floating.browser);
        floating.current = at;
        floating.focused = true;
        let has = floating
            .shown()
            .is_some_and(|id| Some(id) == floating.browser);
        if had != has {
            self.turn_the_browser(window, cx);
        }
        self.focus_floating(window, cx);
        self.remember();
        cx.notify();
    }

    pub(super) fn focus_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.prefs.floating.shown() else {
            return;
        };
        if let Some(pane) = self.panes.get(&shown) {
            pane.view.update(cx, |view, cx| view.focus(window, cx));
        } else if self.files.iter().any(|file| file.id == shown) {
            self.shown_file = Some(shown);
            self.focus_file(window, cx);
        } else {
            self.overlay_focus.focus(window, cx);
        }
    }

    /// Show the browser the pages of where it is seen now: the panel, or the workspace.
    fn turn_the_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.browser_shown_in_panel() && !self.view_shown(crate::groups::Item::Browser) {
            self.turn_browser(window, cx);
            return;
        }
        if !self.browser.is_made() {
            self.make_browser(window, cx);
        }
        self.load_browser(window, cx);
    }

    /// Whether the panel is open with its browser in front, which then has the browser of the window.
    pub(super) fn browser_shown_in_panel(&self) -> bool {
        let floating = &self.prefs.floating;
        floating.config.enabled
            && floating.open
            && floating
                .shown()
                .is_some_and(|id| Some(id) == floating.browser)
    }

    /// The note of the panel that the keys of files are about.
    pub(super) fn floating_note(&self) -> Option<Id> {
        let floating = &self.prefs.floating;
        floating.shown().filter(|id| {
            floating.open && floating.focused && self.files.iter().any(|file| file.id == *id)
        })
    }

    /// Whether `file` is a note of the panel.
    pub(super) fn is_floating_note(&self, file: Id) -> bool {
        self.prefs.floating.tabs.contains(&file)
    }

    /// Show the note of a tab of the panel, opening the panel for it.
    pub(super) fn show_floating_note(
        &mut self,
        file: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let floating = &mut self.prefs.floating;
        if let Some(at) = floating.tabs.iter().position(|id| *id == file) {
            floating.open = floating.config.enabled;
            self.select_floating(at, window, cx);
        }
    }

    /// Take the tabs of closed files out of the panel.
    pub(super) fn drop_floating_notes(&mut self, ids: &[Id]) {
        self.prefs.floating.take(ids);
    }

    /// Read `path` as a note of the panel and show it.
    fn add_floating_note(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.files.iter().find(|file| file.path == path);
        if let Some(id) = open.map(|file| file.id) {
            if self.is_floating_note(id) {
                return self.show_floating_note(id, window, cx);
            }
            // A file has one editor: it comes to the panel.
            let item = crate::groups::Item::File(id);
            for workspace in &mut self.workspaces {
                workspace.groups.retain(|other| other != item);
            }
            if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
                file.workspace = Some(PathBuf::from(FLOATING));
                file.preview = false;
            }
            return self.add_floating(id, window, cx);
        }
        let mut read = self.load(path.to_owned(), window, cx);
        read.workspace = Some(PathBuf::from(FLOATING));
        let id = read.id;
        self.files.push(read);
        self.add_floating(id, window, cx);
    }

    /// A new Markdown file in the folder of the panel, to be typed in.
    fn new_floating_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = start_directory(&self.prefs.floating.config);
        match new_markdown(&root, &root, None) {
            Ok(path) => {
                self.add_floating_note(&path, window, cx);
                self.mark_untitled(Untitled::Empty);
                self.show_source(window, cx);
            }
            Err(error) => {
                self.sidebar
                    .report(trf("Not saved: {}", &[&error.to_string()]));
                cx.notify();
            }
        }
    }

    /// Ask for Markdown files and open them as notes.
    fn open_floating_note(window: &Window, cx: &Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(path) = paths.first() {
                    this.add_floating_note(path, window, cx);
                }
            });
        })
        .detach();
    }

    /// The browser as a tab of the panel: a page more where it is one already.
    fn new_floating_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let floating = &self.prefs.floating;
        if let Some(at) = floating
            .tabs
            .iter()
            .position(|id| Some(*id) == floating.browser)
        {
            self.select_floating(at, window, cx);
            self.new_tab(window, cx);
        } else {
            let id = self.next_id();
            self.prefs.floating.browser = Some(id);
            self.add_floating(id, window, cx);
        }
    }

    /// Close a tab of the panel, asking as for one of a workspace.
    fn close_floating_tab(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.contains_key(&id) {
            self.request_close(vec![id], window, cx);
        } else if Some(id) == self.prefs.floating.browser {
            let shown = self.browser_shown_in_panel();
            self.close_floating_pages(window, cx);
            self.prefs.floating.take(&[id]);
            if shown {
                self.turn_the_browser(window, cx);
            }
            self.focus_floating(window, cx);
            self.remember();
            cx.notify();
        } else {
            self.close_files_then(vec![id], Rc::new(|_, _, _| {}), window, cx);
        }
    }

    /// Take a pane of the panel away. Whether it was one of them.
    pub(super) fn drop_floating(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let floating = &mut self.prefs.floating;
        if !floating.tabs.contains(&id) {
            return false;
        }
        floating.take(&[id]);
        if let Some(pane) = self.panes.remove(&id) {
            pane.view.update(cx, |view, _| view.close());
            if let Some(file) = &pane.status_file {
                let _ = std::fs::remove_file(file);
            }
        }
        if self.prefs.floating.open {
            self.focus_floating(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        self.remember();
        cx.notify();
        true
    }

    /// The terminals of the panel, by their panes.
    pub(super) fn floating_panes(&self) -> &[Id] {
        &self.prefs.floating.tabs
    }

    /// Bring the tabs back: those whose programs still run, and a new shell for one that went with the daemon.
    pub(super) fn restore_floating(
        &mut self,
        saved: &SavedFloating,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for &session in &saved.sessions {
            let pane = match self.backend.attach(session) {
                Ok(opened) => self.add_pane(Ok(opened), Some(session), window, cx),
                Err(Missing::Lost(lost)) => {
                    let mut options = self.floating_shell();
                    if let Some(directory) = lost.directory.filter(|d| d.is_dir()) {
                        options.working_directory = Some(directory);
                    }
                    self.refuse_pictures(&mut options);
                    let (opened, number) = self.backend.restore(options, session);
                    self.add_pane(opened, number, window, cx)
                }
                Err(Missing::Gone) => continue,
            };
            self.prefs.floating.tabs.push(pane);
        }
        for (at, note) in &saved.notes {
            if !note.path.is_file() || self.files.iter().any(|file| file.path == note.path) {
                continue;
            }
            let mut read = self.load(note.path.clone(), window, cx);
            read.workspace = Some(PathBuf::from(FLOATING));
            read.untitled = note.untitled;
            let at = (*at).min(self.prefs.floating.tabs.len());
            self.prefs.floating.tabs.insert(at, read.id);
            self.files.push(read);
        }
        if let Some(at) = saved.browser {
            let id = self.next_id();
            let floating = &mut self.prefs.floating;
            floating.tabs.insert(at.min(floating.tabs.len()), id);
            floating.browser = Some(id);
        }
        let floating = &mut self.prefs.floating;
        #[expect(clippy::cast_precision_loss, reason = "whole pixels of a window")]
        let [right, bottom, width, height] = saved.place.map(|of| of as f32);
        floating.place = Place {
            right,
            bottom,
            width,
            height,
        };
        floating.current = saved.current.min(floating.tabs.len().saturating_sub(1));
        floating.maximized = saved.maximized;
        floating.open = saved.open && floating.config.enabled && !floating.tabs.is_empty();
        if self.browser_shown_in_panel() {
            self.turn_the_browser(window, cx);
        }
    }

    /// The button that shows and hides it, when the settings put it over the window.
    fn floating_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        let label = if self.prefs.floating.open {
            tr("Minimize floating terminal")
        } else {
            tr("Show floating terminal")
        };
        div()
            .id("floating-button")
            .debug_selector(|| "floating-button".to_owned())
            .absolute()
            .right_3()
            .bottom_8()
            .size_9()
            .flex()
            .items_center()
            .justify_center()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .cursor_pointer()
            .occlude()
            .child(Icon::new(IconName::PanelsTopLeft).size_4())
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_floating(window, cx)))
    }

    /// The button of the status bar, when the settings put it there.
    pub(super) fn floating_status(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let config = &self.prefs.floating.config;
        (config.enabled && config.trigger == FloatingTrigger::StatusBar).then(|| {
            div()
                .id("floating-status")
                .debug_selector(|| "floating-status".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .child(Icon::new(IconName::PanelsTopLeft).size_3())
                .child(tr("Floating terminal"))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_floating(window, cx)))
        })
    }

    fn floating_tabs(&self, cx: &Context<Self>) -> Div {
        let floating = &self.prefs.floating;
        let tabs = floating.tabs.iter().enumerate().map(|(at, &id)| {
            let title = self.floating_tab_title(at, id, cx);
            div()
                .id(("floating-tab", at))
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .rounded_md()
                .max_w(px(180.))
                .cursor_pointer()
                .when(at == floating.current, |tab| tab.bg(cx.theme().accent))
                .child(div().truncate().child(title))
                .child(
                    div()
                        .id(("floating-close", at))
                        .debug_selector(move || format!("floating-close-{at}"))
                        .child(Icon::new(IconName::X).size_3())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_floating_tab(id, window, cx);
                        })),
                )
                .on_aux_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.is_middle_click() {
                        this.close_floating_tab(id, window, cx);
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_floating(at, window, cx);
                }))
        });
        div().flex().min_w_0().gap_1().children(tabs)
    }

    fn floating_control(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        cx: &Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .p_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|control| control.bg(cx.theme().accent))
            .child(Icon::new(icon).size_3p5())
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tr(label)).build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
    }

    fn floating_title(&self, cx: &Context<Self>) -> Div {
        let maximized = self.prefs.floating.maximized;
        let (icon, label) = if maximized {
            (IconName::Minimize2, "Restore")
        } else {
            (IconName::Maximize2, "Maximize")
        };
        let new = Self::floating_new_menu(cx);
        let size = Self::floating_control("floating-size", icon, label, cx, |this, _, cx| {
            this.prefs.floating.maximized = !this.prefs.floating.maximized;
            this.remember();
            cx.notify();
        });
        let hide = Self::floating_control(
            "floating-hide",
            IconName::Minus,
            "Minimize",
            cx,
            Self::toggle_floating,
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .p_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.grab_floating(Grip::Move, event.position, cx);
                }),
            )
            .child(self.floating_tabs(cx))
            .child(new)
            .child(div().flex_1())
            .child(size)
            .child(hide)
    }

    /// What the tab `id`, at the place `at`, is called.
    fn floating_tab_title(&self, at: usize, id: Id, cx: &App) -> String {
        if let Some(file) = self.files.iter().find(|file| file.id == id) {
            let name = file.path.file_name().unwrap_or_default().to_string_lossy();
            let unsaved = if file.unsaved(cx) { " •" } else { "" };
            return format!("{name}{unsaved}");
        }
        if Some(id) == self.prefs.floating.browser {
            return self.floating_browser_title();
        }
        let title = self.panes.get(&id).map(|pane| pane.view.read(cx).title());
        title.filter(|title| !title.is_empty()).map_or_else(
            || trf("Terminal {}", &[&(at + 1).to_string()]),
            str::to_owned,
        )
    }

    /// What is under the title bar: the tab that is shown, or what can be opened.
    fn floating_body(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let shown = self.prefs.floating.shown();
        if let Some(pane) = shown.and_then(|id| self.panes.get(&id)) {
            return pane.view.clone().into_any_element();
        }
        if let Some(file) = shown.and_then(|id| self.files.iter().find(|file| file.id == id)) {
            return self.file_view_of(file, self.prefs.floating.focused, cx);
        }
        if self.browser_shown_in_panel() {
            return self.browser_view(self.prefs.floating.focused, cx);
        }
        Self::floating_empty(window, cx).into_any_element()
    }

    /// The button for a new tab, with what the panel can open.
    fn floating_new_menu(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        div()
            .debug_selector(|| "floating-new".to_owned())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("floating-new")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .dropdown_menu(move |menu, _, _| {
                        type Act = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);
                        let entries: [(&str, Act); 4] = [
                            ("New Terminal", Self::new_floating_tab),
                            ("New Browser", Self::new_floating_browser),
                            ("New Markdown Note", Self::new_floating_note),
                            ("Open Markdown Note", |_, window, cx| {
                                Self::open_floating_note(window, cx);
                            }),
                        ];
                        entries.into_iter().fold(menu, |menu, (label, act)| {
                            let workbench = workbench.clone();
                            menu.item(PopupMenuItem::new(tr(label)).on_click(
                                move |_, window, cx| {
                                    let _ = workbench.update(cx, |this, cx| act(this, window, cx));
                                },
                            ))
                        })
                    }),
            )
    }

    /// What the panel shows without a tab.
    fn floating_empty(window: &Window, cx: &Context<Self>) -> Div {
        let entry = |id: &'static str,
                     icon: IconName,
                     label: &'static str,
                     keys: Option<Kbd>,
                     act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .w(px(360.))
                .h_8()
                .px_3()
                .rounded_md()
                .cursor_pointer()
                .hover(|entry| entry.bg(cx.theme().accent))
                .child(Icon::new(icon).size_3p5())
                .child(div().flex_1().child(tr(label)))
                .children(keys)
                .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
        };
        let terminal = Kbd::binding_for_action(&NewTab, None, window);
        let hide = Kbd::binding_for_action(&ClosePane, None, window);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_1()
            .child(entry(
                "floating-empty-terminal",
                IconName::SquareTerminal,
                "New Terminal",
                terminal,
                Self::new_floating_tab,
            ))
            .child(entry(
                "floating-empty-note",
                IconName::FileText,
                "New Markdown Note",
                None,
                Self::new_floating_note,
            ))
            .child(entry(
                "floating-empty-open",
                IconName::FileText,
                "Open Markdown Note",
                None,
                |_, window, cx| Self::open_floating_note(window, cx),
            ))
            .child(entry(
                "floating-empty-browser",
                IconName::Globe,
                "New Browser",
                None,
                Self::new_floating_browser,
            ))
            .child(entry(
                "floating-empty-minimize",
                IconName::Minus,
                "Minimize",
                hide,
                Self::toggle_floating,
            ))
    }

    fn grab_floating(&mut self, what: Grip, at: Point<Pixels>, cx: &mut Context<Self>) {
        let floating = &mut self.prefs.floating;
        if !floating.maximized {
            floating.drag = Some(Drag {
                what,
                from: pair(at),
                place: floating.place,
            });
            cx.notify();
        }
    }

    /// The veil that follows the mouse while the panel is held, wherever it goes.
    fn floating_hold(drag: Drag, cx: &Context<Self>) -> Div {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    let now = pair(event.position);
                    let moved = (now.0 - drag.from.0, now.1 - drag.from.1);
                    let size = pair(Point {
                        x: window.viewport_size().width,
                        y: window.viewport_size().height,
                    });
                    this.prefs.floating.place = drag.place.dragged(drag.what, moved, size);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.prefs.floating.drag = None;
                    this.remember();
                    cx.notify();
                }),
            )
    }

    fn floating_edge((across, down): (i8, i8), cx: &Context<Self>) -> Stateful<Div> {
        let name = format!("floating-edge-{across}-{down}");
        let edge = div()
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name)
            .absolute()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.grab_floating(Grip::Edge { across, down }, event.position, cx);
                }),
            );
        let edge = match across {
            -1 => edge.left_0(),
            1 => edge.right_0(),
            _ => edge.left_2().right_2(),
        };
        let edge = match down {
            -1 => edge.top_0(),
            1 => edge.bottom_0(),
            _ => edge.top_2().bottom_2(),
        };
        match (across, down) {
            (0, -1) => edge.h_2().cursor_n_resize(),
            (0, _) => edge.h_2().cursor_s_resize(),
            (-1, 0) => edge.w_2().cursor_w_resize(),
            // Narrower, so that the bar of the scrollback stays clear.
            (_, 0) => edge.w_1().cursor_e_resize(),
            (-1, -1) | (1, 1) => edge.size_3().cursor_nwse_resize(),
            _ => edge.size_3().cursor_nesw_resize(),
        }
    }

    fn floating_panel(&self, window: &Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let floating = &self.prefs.floating;
        if !floating.open {
            return None;
        }
        let body = self.floating_body(window, cx);
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let place = if floating.maximized {
            Place {
                right: MAXIMIZED_MARGIN,
                bottom: MAXIMIZED_BOTTOM,
                width: MAXIMIZED_MARGIN.mul_add(-2., width),
                height: height - TOP - MAXIMIZED_BOTTOM,
            }
        } else {
            floating.place.within((width, height))
        };
        let edges = (!floating.maximized).then(|| EDGES.map(|edge| Self::floating_edge(edge, cx)));
        Some(
            div()
                .id("floating-panel")
                .debug_selector(|| "floating-panel".to_owned())
                .child(self.tour_anchor(TourTarget::FloatingPanel))
                .absolute()
                .right(px(place.right))
                .bottom(px(place.bottom))
                .w(px(place.width))
                .h(px(place.height))
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .shadow_lg()
                .occlude()
                .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                    this.prefs.floating.focused = true;
                    cx.notify();
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.prefs.floating.focused = false;
                    cx.notify();
                }))
                // The keys for tabs are about its tabs while it has the focus.
                .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                    this.new_floating_tab(window, cx);
                }))
                .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                    this.close_shown_floating(window, cx);
                }))
                .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                    this.close_shown_floating(window, cx);
                }))
                .child(self.floating_title(cx))
                .child(div().flex_1().min_h_0().child(body))
                .children(self.orchestration_card(cx))
                .children(edges.into_iter().flatten()),
        )
    }

    fn close_shown_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.prefs.floating.shown() {
            Some(id) => self.close_floating_tab(id, window, cx),
            None => self.toggle_floating(window, cx),
        }
    }

    /// The panel, its button and what follows the mouse, over the window.
    pub(super) fn floating_layer(&self, window: &Window, cx: &Context<Self>) -> Vec<AnyElement> {
        let config = &self.prefs.floating.config;
        if !config.enabled {
            return Vec::new();
        }
        let panel = self.floating_panel(window, cx);
        let button =
            (config.trigger == FloatingTrigger::FloatingButton).then(|| self.floating_button(cx));
        let hold = self.prefs.floating.drag;
        let hold = hold.map(|drag| Self::floating_hold(drag, cx));
        let dialog = self.orchestration_dialog(cx);
        panel
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain(button.map(IntoElement::into_any_element))
            .chain(hold.map(IntoElement::into_any_element))
            .chain(dialog)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Grip, Place};

    #[test]
    fn the_panel_stays_in_the_window() {
        let window = (1280., 800.);
        let place = Place::default();
        assert_eq!(place.within(window), place);
        let moved = place.dragged(Grip::Move, (5000., 5000.), window);
        assert_eq!((moved.right, moved.bottom), (8., 8.));
        let corner = |across, down| Grip::Edge { across, down };
        let smaller = place.dragged(corner(-1, -1), (900., 900.), window);
        assert_eq!((smaller.width, smaller.height), (420., 280.));
        let grown = place.dragged(corner(1, 1), (10., 20.), window);
        assert_eq!((grown.width, grown.right), (930., 14.));
        // An edge changes one side only; the one across from it stays where it is.
        let wider = place.dragged(corner(-1, 0), (-30., 50.), window);
        assert_eq!((wider.width, wider.height, wider.right), (950., 560., 24.));
        let taller = place.dragged(corner(0, -1), (50., -30.), window);
        assert_eq!(
            (taller.width, taller.height, taller.bottom),
            (920., 590., 84.)
        );
    }
}
