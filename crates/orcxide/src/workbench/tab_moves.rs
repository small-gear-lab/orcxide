// Which tabs may move to another workspace, by a drag onto its card or from the menu of the tab, what is said when
// one may not, and the workspace that a held tab opens follow Orca (https://github.com/stablyai/orca), commit
// ff0a65441, the last two at 1cabaf6c6:
//   src/renderer/src/lib/workspace/tab-moves/move-tab-to-workspace.ts
//   src/renderer/src/lib/workspace/tab-moves/tab-move-targets.ts
//   src/renderer/src/components/tab-group/drag/use-tab-window-drag.ts
//   src/renderer/src/components/tab-group/drag/workspace-hold-preview.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Move a tab to another workspace of its host, with its programs running; a page of the browser among them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::palette::{Kind, Target};
use super::tabs::Dragged;
use super::{Overlay, Workbench};
use crate::browser::tabs::{host_of, key, ssh_key};
use crate::groups::Item;
use crate::i18n::tr;

/// As long as a dragged tab rests on a workspace before that workspace shows.
const HOLD: Duration = Duration::from_millis(350);

/// A page of the browser while it is dragged to a workspace.
#[derive(Clone)]
pub(super) struct DraggedPage {
    pub(super) id: String,
    pub(super) title: SharedString,
}

impl Render for DraggedPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .text_xs()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .child(self.title.clone())
    }
}

/// What is kept while a tab is on its way to another workspace.
#[derive(Default)]
pub(super) struct Moving {
    /// The tab that "Move to Workspace…" was chosen for.
    pub(super) asked: Option<Item>,
    /// The page of the browser that it was chosen for, in place of a tab.
    pub(super) asked_page: Option<String>,
    /// The workspace whose card a dragged tab rests on, as the browser keeps it, and that tab.
    over: Option<String>,
    held: Option<Held>,
}

/// What is dragged over a workspace.
#[derive(Clone)]
enum Held {
    Tab(Item),
    Page(String),
}

/// The workspace that a held tab would open.
#[derive(Clone)]
enum Under {
    Local(PathBuf),
    /// A directory of an SSH host, which opens when it has a terminal.
    Host(String, PathBuf),
}

impl Under {
    fn key(&self) -> String {
        match self {
            Self::Local(path) => key(Some(path)),
            Self::Host(host, directory) => ssh_key(host, Some(directory)),
        }
    }
}

impl Workbench {
    /// The workspaces of the sidebar that would take the tab.
    pub(super) fn tab_move_targets(&self, item: Item, cx: &App) -> Vec<(String, Target)> {
        let Some(from) = self.workspace_holding(item) else {
            return Vec::new();
        };
        let from = self.workspaces[from].path.as_deref();
        self.thread_places()
            .into_iter()
            .filter_map(|(label, path)| Some((label, path?)))
            .filter(|(_, to)| from != Some(to) && self.refuses_tab_move(item, to, cx).is_none())
            .map(|(label, to)| (label, Target::MoveTab(to)))
            .collect()
    }

    /// Ask which workspace the tab moves to.
    pub(super) fn ask_tab_move(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.tab_moves.asked = Some(item);
        self.sidebar.tab_moves.asked_page = None;
        self.palette = None;
        self.open_palette(Kind::MoveTab, window, cx);
    }

    /// The workspaces that would take a page of the browser: all others of this window that are on its host.
    pub(super) fn page_move_targets(&self, cx: &App) -> Vec<(String, Target)> {
        let from = self.browser_key();
        let Some(host) = host_of(&from) else {
            let from = self.workspace().path.as_deref();
            return self
                .thread_places()
                .into_iter()
                .filter_map(|(label, path)| Some((label, path?)))
                .filter(|(_, to)| from != Some(to) && self.elsewhere(to, cx).is_none())
                .map(|(label, to)| (label, Target::MoveTab(to)))
                .collect();
        };
        // The worktrees of the repositories on the host, and whatever else a terminal is on there.
        let listed = self.hosts.listed.iter();
        let listed = listed.filter(|(remote, _)| remote.host == host);
        let worktrees = listed
            .filter_map(|(_, listed)| listed.as_ref().ok())
            .flatten();
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let terminals = tabs.filter_map(|tab| tab.host.as_ref());
        let terminals = terminals.filter(|place| place.host == host);
        let places = worktrees
            .map(|worktree| Some(worktree.path.clone()))
            .chain(terminals.map(|place| place.directory.clone()));
        let mut targets: Vec<(String, Target)> = Vec::new();
        for directory in places {
            let kept = ssh_key(host, directory.as_deref());
            let said = directory.map_or_else(
                || host.to_owned(),
                |directory| format!("{host}:{}", directory.display()),
            );
            if kept != from && targets.iter().all(|(label, _)| *label != said) {
                targets.push((said, Target::MovePage(kept)));
            }
        }
        targets
    }

    /// Ask which workspace the page of the browser moves to.
    pub(super) fn ask_page_move(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.tab_moves.asked = None;
        self.sidebar.tab_moves.asked_page = Some(id);
        self.palette = None;
        self.open_palette(Kind::MoveTab, window, cx);
    }

    /// A tab that was dragged over from another workspace, and let go in the shown one, moves here.
    pub(super) fn brought_over(
        &mut self,
        item: Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let elsewhere = self
            .workspace_holding(item)
            .is_some_and(|from| from != self.active);
        let here = self.workspace().path.clone();
        match here {
            Some(here) if elsewhere => {
                self.move_tab_to_workspace(item, here, window, cx);
                true
            }
            _ => false,
        }
    }

    /// Start or stop waiting for the workspace under a dragged tab to open.
    fn hold_over(&mut self, under: Under, over: bool, window: &Window, cx: &Context<Self>) {
        let to = under.key();
        if !over {
            if self.sidebar.tab_moves.over.as_ref() == Some(&to) {
                self.sidebar.tab_moves.over = None;
            }
            return;
        }
        if self.sidebar.tab_moves.over.as_ref() == Some(&to)
            || self.browser_key() == to
            || matches!(&under, Under::Local(path) if self.elsewhere(path, cx).is_some())
        {
            return;
        }
        self.sidebar.tab_moves.over = Some(to.clone());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let origin = this.update_in(cx, |this, window, cx| {
                if this.sidebar.tab_moves.over.as_ref() != Some(&to) || !cx.has_active_drag() {
                    return None;
                }
                this.sidebar.tab_moves.over = None;
                let origin = (this.workspace().path.clone(), this.tab().map(|tab| tab.id));
                this.open_under(&under, window, cx).then_some(origin)
            });
            let Ok(Some((origin, tab))) = origin else {
                return;
            };
            // Back to where the drag started when the tab did not come along.
            while this
                .update(cx, |_, cx| cx.has_active_drag())
                .unwrap_or(false)
            {
                cx.background_executor().timer(HOLD / 7).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let came = match this.sidebar.tab_moves.held.take() {
                    Some(Held::Tab(item)) => this.workspace_holding(item) == Some(this.active),
                    Some(Held::Page(id)) => {
                        this.browser.owner_of(&id) == Some(this.browser_key().as_str())
                    }
                    None => false,
                };
                if !came && this.browser_key() == to {
                    this.show_workspace(origin, window, cx);
                    let mut tabs = this.workspace().tabs.iter();
                    if let Some(at) = tabs.position(|one| Some(one.id) == tab) {
                        this.show_tab(at, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Show the workspace that a tab rests on; false for one that would have to start a program to be shown.
    fn open_under(&mut self, under: &Under, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (path, at) = match under {
            Under::Local(path) => (Some(path.clone()), None),
            Under::Host(host, directory) => {
                let found = self.workspaces.iter().find_map(|workspace| {
                    let at = workspace.tabs.iter().position(|tab| {
                        tab.host.as_ref().is_some_and(|place| {
                            place.host == *host && place.directory.as_ref() == Some(directory)
                        })
                    })?;
                    Some((workspace.path.clone(), at))
                });
                let Some((path, at)) = found else {
                    return false;
                };
                (path, Some(at))
            }
        };
        self.show_workspace(path, window, cx);
        if let Some(at) = at {
            self.show_tab(at, window, cx);
        }
        true
    }

    /// Let a page of the browser be dropped into what is shown, after the drag opened another workspace.
    pub(super) fn takes_pages<E: InteractiveElement>(element: E, cx: &Context<Self>) -> E {
        element
            .drag_over::<DraggedPage>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, dragged: &DraggedPage, window, cx| {
                let here = this.browser_key();
                if this.browser.owner_of(&dragged.id) == Some(here.as_str()) {
                    return;
                }
                this.move_page(&dragged.id, &here, window, cx);
                if this.browser.owner_of(&dragged.id) == Some(here.as_str()) {
                    this.bring_page_forward(dragged.id.clone(), window, cx);
                }
            }))
    }

    /// Let a page of the browser be dropped on the row of a directory of an SSH host, which opens under it.
    pub(super) fn takes_pages_on_host<E: InteractiveElement>(
        row: E,
        host: String,
        directory: PathBuf,
        cx: &Context<Self>,
    ) -> E {
        let under = Under::Host(host, directory);
        let kept = under.key();
        row.drag_over::<DraggedPage>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<DraggedPage>, window, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    if over {
                        let id = event.drag(cx).id.clone();
                        this.sidebar.tab_moves.held = Some(Held::Page(id));
                    }
                    this.hold_over(under.clone(), over, window, cx);
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &DraggedPage, window, cx| {
                this.move_page(&dragged.id, &kept, window, cx);
            }))
    }

    /// Why the tab does not go to the workspace at `to`; none when it goes.
    fn refuses_tab_move(&self, item: Item, to: &Path, cx: &App) -> Option<&'static str> {
        let stays = "This tab belongs to its workspace.";
        match item {
            Item::Terminal(id) => {
                let (from, tab) = self.workspaces.iter().find_map(|workspace| {
                    let tab = workspace.tabs.iter().find(|tab| tab.id == id)?;
                    Some((workspace.path.as_deref(), tab))
                })?;
                if tab.host.is_some() {
                    return Some("Tabs can only move between workspaces on the same host.");
                }
                // A chat of a bot is its own.
                (self.bot_of(from).is_some()).then_some(stays)
            }
            Item::File(id) => {
                let file = self.files.iter().find(|file| file.id == id)?;
                let open = self.files.iter().any(|other| {
                    other.id != id
                        && other.path == file.path
                        && other.workspace.as_deref() == Some(to)
                });
                open.then_some("This file is already open in that workspace.")
            }
            _ => Some(stays),
        }
        .or_else(|| {
            self.elsewhere(to, cx)
                .map(|_| "Could not move the tab to that workspace.")
        })
    }

    /// "Move to Workspace…" in the menu of a tab that another workspace would take.
    pub(super) fn move_entry(
        workbench: &WeakEntity<Self>,
        item: Item,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let takes = workbench
            .upgrade()
            .is_some_and(|this| !this.read(cx).tab_move_targets(item, cx).is_empty());
        if !takes {
            return menu;
        }
        let workbench = workbench.clone();
        menu.item(
            PopupMenuItem::new(tr("Move to Workspace…")).on_click(move |_, window, cx| {
                let _ = workbench.update(cx, |this, cx| this.ask_tab_move(item, window, cx));
            }),
        )
    }

    /// The workspace that holds the tab.
    fn workspace_holding(&self, item: Item) -> Option<usize> {
        match item {
            Item::Terminal(id) => self
                .workspaces
                .iter()
                .position(|workspace| workspace.tabs.iter().any(|tab| tab.id == id)),
            Item::File(id) => {
                let of = &self.files.iter().find(|file| file.id == id)?.workspace;
                self.workspaces.iter().position(|w| w.path == *of)
            }
            _ => None,
        }
    }

    /// Let a tab be dropped on the card of the workspace at `to`.
    pub(super) fn takes_tabs(
        card: Stateful<Div>,
        to: PathBuf,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (held, held_for_page) = (to.clone(), to.clone());
        let page_to = to.clone();
        card.drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .drag_over::<DraggedPage>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<DraggedPage>, window, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    if over {
                        let id = event.drag(cx).id.clone();
                        this.sidebar.tab_moves.held = Some(Held::Page(id));
                    }
                    this.hold_over(Under::Local(held_for_page.clone()), over, window, cx);
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &DraggedPage, window, cx| {
                this.move_page_to_workspace(&dragged.id, &page_to, window, cx);
            }))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<Dragged>, window, cx| {
                    let over = event.bounds.contains(&event.event.position);
                    if over {
                        this.sidebar.tab_moves.held = Some(Held::Tab(event.drag(cx).item));
                    }
                    this.hold_over(Under::Local(held.clone()), over, window, cx);
                }),
            )
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                this.move_tab_to_workspace(dragged.item, to.clone(), window, cx);
            }))
    }

    /// Move a tab to the workspace at `to` and show it there.
    pub(super) fn move_tab_to_workspace(
        &mut self,
        item: Item,
        to: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.workspace_holding(item) else {
            return;
        };
        if self.workspaces[from].path.as_ref() == Some(&to) {
            return;
        }
        if let Some(why) = self.refuses_tab_move(item, &to, cx) {
            self.sidebar.problem = Some(tr(why).into());
            cx.notify();
            return;
        }
        let into = self.workspace_of(Some(to.clone()));
        match item {
            Item::Terminal(id) => {
                let source = &mut self.workspaces[from];
                let Some(index) = source.tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                let tab = source.tabs.remove(index);
                if index < source.current {
                    source.current -= 1;
                }
                source.current = source.current.min(source.tabs.len().saturating_sub(1));
                let target = &mut self.workspaces[into];
                target.current = target.tabs.len();
                target.tabs.push(tab);
            }
            Item::File(id) => {
                if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
                    file.workspace = Some(to.clone());
                }
            }
            _ => return,
        }
        if from == self.active {
            self.sync_groups();
        } else {
            self.workspaces[from].groups.retain(|held| held != item);
        }
        // A page over the workspace gives way to what was moved.
        if self.overlay != Some(Overlay::File) {
            self.overlay = None;
        }
        self.show_workspace(Some(to), window, cx);
        match item {
            Item::Terminal(id) => {
                let index = self.workspace().tabs.iter().position(|tab| tab.id == id);
                if let Some(index) = index {
                    self.show_tab(index, window, cx);
                }
            }
            _ => self.bring_forward(item),
        }
        self.remember();
        cx.notify();
    }
}
