// What the menus offer, their words and what becomes of a window that is closed follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/sidebar/workspace-actions/context-menu/WorktreeWindowMenuItems.tsx
//   src/renderer/src/components/tab-bar/pane-actions/TabWindowMenuItems.tsx
//   src/renderer/src/components/window-ownership/WindowMarkerBadge.tsx
//   src/renderer/src/components/tab-bar/pane-actions/tab-window-menu-model.ts
//   src/renderer/src/components/tab-group/panel/TabGroupPaneActionsMenu.tsx
//   src/main/runtime/window-ownership/browser-target-window-owner.ts
//   src/main/runtime/window-ownership/window-ownership-close-release.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Several windows. Each has a workbench of its own with the tabs that are in it; a tab is in one of them. They share
//! the daemon, so that a tab goes from one to another with its programs running. The first window is the main one:
//! what goes on once for the program goes on there, and closing another gives it its tabs back.

use crate::window_state;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;
use orcxide_protocol::SessionId;
use orcxide_terminal::SpawnOptions;

use super::file_view::FileView;
use super::{Pane, Tab, Workbench, Workspace, sidebar_menu::entry};
use crate::groups::{Item, Side};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::requests::Claim;
use crate::saved::{Asleep, Saved, SavedFile, SavedWindow};
use crate::status::Status;

/// What gives a window the settings, as the first one was given them.
pub type Setup = Rc<dyn Fn(&mut Workbench, &mut Window, &mut Context<Workbench>)>;

/// The number of the main window.
pub(super) const MAIN: u32 = 0;

/// What the windows remember together: the daemon keeps one layout.
#[derive(Default)]
struct Kept {
    main: Option<Saved>,
    others: BTreeMap<u32, SavedWindow>,
    last: u32,
}

/// What a workbench knows of its window among the others.
#[derive(Default)]
pub(super) struct Windows {
    /// The pane that is being uncovered after a split or a close.
    pub(super) split_motion: Option<super::split_motion::Motion>,
    pub(super) number: u32,
    kept: Rc<RefCell<Kept>>,
    setup: Option<Setup>,
    /// The size and place of a window beside the main one, whose own are kept in a file.
    bounds: window_state::Kept,
    bounds_later: Option<Task<()>>,
}

#[derive(Clone)]
struct Member {
    number: u32,
    workbench: WeakEntity<Workbench>,
    window: AnyWindowHandle,
}

/// The windows that are open.
#[derive(Default)]
struct Registry(Vec<Member>);

impl Global for Registry {}

/// The first window of the program, while it is open.
pub(super) fn main_window(cx: &App) -> Option<Other> {
    let registry = cx.try_global::<Registry>()?;
    let main = registry.0.iter().find(|member| member.number == MAIN)?;
    Some(Other {
        number: MAIN,
        workbench: main.workbench.upgrade()?,
        window: main.window,
    })
}

/// Another window.
pub(super) struct Other {
    pub(super) number: u32,
    pub(super) workbench: Entity<Workbench>,
    pub(super) window: AnyWindowHandle,
}

/// What is moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Moved {
    Tab(Id),
    Workspace(Option<PathBuf>),
    /// Several workspaces at once, as the homes of the bots that are picked.
    Workspaces(Vec<Option<PathBuf>>),
    /// The tab of a file, by its number.
    File(Id),
    /// The tab of the diffs, of the commit graph or of the browser of a workspace.
    View(Option<PathBuf>, Item),
    /// A group of tabs of a workspace, by its number.
    Group(Option<PathBuf>, Id),
    All,
}

/// Where to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    New,
    Window(u32),
}

/// What of one workspace goes to another window.
struct Packed {
    path: Option<PathBuf>,
    tabs: Vec<(Tab, Vec<(Id, Pane)>)>,
    files: Vec<SavedFile>,
    asleep: Vec<Asleep>,
    /// The file that was moved on its own, which is shown where it arrives.
    shows_file: bool,
    /// The tab of the diffs, the graph or the browser that was moved on its own.
    view: Option<Item>,
    /// The tabs of the group that was moved, in the order of its strip, and the one it showed.
    group: Option<PackedGroup>,
}

struct PackedGroup {
    tabs: Vec<InGroup>,
    shown: Option<usize>,
}

/// A tab of a group on its way, by what it can be found again with where it arrives.
enum InGroup {
    /// By the number it had.
    Terminal(Id),
    File(PathBuf),
    View(Item),
}

impl Workbench {
    /// How the other windows are given the settings.
    pub fn set_window_setup(&mut self, setup: Setup) {
        self.windows.setup = Some(setup);
    }

    pub(super) const fn window_number(&self) -> u32 {
        self.windows.number
    }

    pub(super) const fn is_secondary(&self) -> bool {
        self.windows.number != MAIN
    }

    /// Make this window known to the others.
    pub(super) fn register_window(&self, window: &Window, cx: &mut Context<Self>) {
        let member = Member {
            number: self.windows.number,
            workbench: cx.weak_entity(),
            window: window.window_handle(),
        };
        let registry = cx.default_global::<Registry>();
        registry.0.retain(|m| m.number != member.number);
        registry.0.push(member);
    }

    pub(super) fn own_window(&self, cx: &App) -> Option<(u32, Entity<Self>, AnyWindowHandle)> {
        let registry = cx.try_global::<Registry>()?;
        let number = self.windows.number;
        let member = registry.0.iter().find(|m| m.number == number)?;
        Some((number, member.workbench.upgrade()?, member.window))
    }

    /// The id that Copy Tab ID gives: that of a tab of a window beside the main one says which window.
    pub(super) fn copied_tab_id(&self, id: Id) -> String {
        if self.windows.number == MAIN {
            id.to_string()
        } else {
            format!("{}.{id}", self.windows.number)
        }
    }

    /// The other windows, the main one first.
    pub(super) fn other_windows(&self, cx: &App) -> Vec<Other> {
        let Some(registry) = cx.try_global::<Registry>() else {
            return Vec::new();
        };
        let mut others: Vec<Other> = registry
            .0
            .iter()
            .filter(|m| m.number != self.windows.number)
            .filter_map(|m| {
                Some(Other {
                    number: m.number,
                    workbench: m.workbench.upgrade()?,
                    window: m.window,
                })
            })
            .collect();
        others.sort_by_key(|other| other.number);
        others
    }

    /// From a window beside the main one, have the main one do `what`; false in the main one.
    pub(super) fn tell_main(
        &self,
        what: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_secondary() {
            return false;
        }
        if let Some(main) = self.window_of(MAIN, cx) {
            cx.defer(move |cx| main.workbench.update(cx, what));
        }
        true
    }

    /// The window of the number, when it is another than this.
    pub(super) fn window_of(&self, number: u32, cx: &App) -> Option<Other> {
        let others = self.other_windows(cx);
        others.into_iter().find(|other| other.number == number)
    }

    /// The files with changes that are not on disk, in every window.
    pub(super) fn unsaved_anywhere(&self, cx: &App) -> Vec<PathBuf> {
        let mut unsaved = self.unsaved_files(cx);
        for other in self.other_windows(cx) {
            unsaved.extend(other.workbench.read(cx).unsaved_files(cx));
        }
        unsaved
    }

    /// Whether this window has something of the workspace.
    pub(super) fn holds(&self, path: Option<&Path>) -> bool {
        self.workspaces
            .iter()
            .any(|w| w.path.as_deref() == path && Self::has_tabs(w))
            || self.files.iter().any(|f| f.workspace.as_deref() == path)
    }

    /// Whether the workspace has a tab that is not a file, or one that is asleep.
    fn has_tabs(workspace: &Workspace) -> bool {
        let mut items = workspace.groups.iter().flat_map(|group| &group.items);
        !workspace.tabs.is_empty()
            || !workspace.asleep.is_empty()
            || items.any(|item| item.is_view())
    }

    /// The other window that has the browser tab of the workspace that is shown, when this one has not.
    fn browser_window(&self, cx: &App) -> Option<Other> {
        let path = self.workspace().path.clone();
        let has = |of: &Self| {
            let found = of.workspaces.iter().find(|w| w.path == path);
            found.is_some_and(|w| w.groups.of(Item::Browser).is_some())
        };
        if has(self) {
            return None;
        }
        self.other_windows(cx)
            .into_iter()
            .find(|other| has(other.workbench.read(cx)))
    }

    /// Show the browser of the workspace in the window that has its tab, with the page of `link` when one is given.
    /// Whether there is such a window.
    pub(super) fn browser_shown_elsewhere(
        &self,
        link: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(other) = self.browser_window(cx) else {
            return false;
        };
        let path = self.workspace().path.clone();
        cx.defer(move |cx| {
            let _ = other.window.update(cx, |_, window, cx| {
                window.activate_window();
                other.workbench.update(cx, |this, cx| {
                    if this.workspace().path != path {
                        this.enter_workspace(path);
                    }
                    match link {
                        Some(link) => this.open_link_in(link, true, window, cx),
                        None => this.go_to_item(Item::Browser, window, cx),
                    }
                });
            });
        });
        true
    }

    /// The other window the workspace is in, when this one has nothing of it.
    pub(super) fn elsewhere(&self, path: &Path, cx: &App) -> Option<Other> {
        if self.holds(Some(path)) {
            return None;
        }
        self.other_windows(cx)
            .into_iter()
            .find(|other| other.workbench.read(cx).holds(Some(path)))
    }

    /// The sessions that are shown in other windows.
    pub(super) fn sessions_elsewhere(&self, cx: &App) -> HashSet<SessionId> {
        self.other_windows(cx)
            .iter()
            .flat_map(|other| {
                let other = other.workbench.read(cx);
                let mut sessions = other.own_sessions_here();
                sessions.extend(other.working_sessions());
                sessions
            })
            .collect()
    }

    /// What the agents of a workspace in other windows are doing.
    pub(super) fn status_elsewhere(&self, path: &PathBuf, cx: &App) -> Option<Status> {
        self.other_windows(cx)
            .iter()
            .filter_map(|other| other.workbench.read(cx).agent_status(path))
            .max()
    }

    /// The mark of a workspace that is in another window.
    pub(super) fn window_marker(&self, path: &Path, cx: &App) -> Option<AnyElement> {
        self.elsewhere(path, cx)?;
        let marker = div()
            .id("in-another-window")
            .debug_selector(|| "in-another-window".to_owned())
            .flex_none()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::AppWindow).size_3())
            .tooltip(|window, cx| Tooltip::new(tr("In another window")).build(window, cx));
        Some(marker.into_any_element())
    }

    /// Show a workspace of another window there.
    pub(super) fn show_elsewhere(&self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let Some(other) = self.elsewhere(&path, cx) else {
            return false;
        };
        cx.defer(move |cx| {
            let _ = other.window.update(cx, |_, window, cx| {
                window.activate_window();
                other.workbench.update(cx, |this, cx| {
                    this.show_workspace(Some(path), window, cx);
                });
            });
        });
        true
    }

    /// End what other windows have of a workspace that is gone.
    pub(super) fn drop_elsewhere(&self, path: &Path, cx: &mut Context<Self>) {
        for other in self.other_windows(cx) {
            if !other.workbench.read(cx).holds(Some(path)) {
                continue;
            }
            let path = path.to_owned();
            cx.defer(move |cx| {
                let _ = other.window.update(cx, |_, window, cx| {
                    other.workbench.update(cx, |this, cx| {
                        this.drop_workspace(&path, window, cx);
                    });
                });
            });
        }
    }

    /// Keep what this window looks like beside what the others look like, and give all of it.
    pub(super) fn with_the_others(&self, mine: Saved) -> Option<Saved> {
        let mut kept = self.windows.kept.borrow_mut();
        if self.windows.number == MAIN {
            kept.main = Some(mine);
        } else {
            let part = SavedWindow {
                workspaces: mine.workspaces,
                active: mine.active,
                bounds: self.windows.bounds,
            };
            kept.others.insert(self.windows.number, part);
        }
        let mut whole = kept.main.clone()?;
        whole.windows = kept.others.values().cloned().collect();
        Some(whole)
    }

    /// What is remembered of the size and place of this window.
    #[cfg(test)]
    pub(super) fn kept_bounds(&self) -> Option<[i16; 4]> {
        let saved = self.windows.kept.borrow();
        saved.others.get(&self.windows.number)?.bounds.bounds
    }

    /// Remember the size and place of this window as they change.
    fn follow_bounds(window: &mut Window, cx: &Context<Self>) {
        cx.observe_window_bounds(window, |this, window, cx| {
            let next = window_state::next(this.windows.bounds, window.window_bounds());
            if next == this.windows.bounds {
                return;
            }
            this.windows.bounds = next;
            // A drag of an edge changes the size many times a second.
            this.windows.bounds_later = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let _ = this.update(cx, |this, _| this.remember());
            }));
        })
        .detach();
    }

    /// Open again the windows that were beside the main one.
    pub(super) fn reopen_windows(&self, saved: &Saved, cx: &mut Context<Self>) {
        let parts: Vec<SavedWindow> = saved.windows.clone();
        if parts.is_empty() {
            return;
        }
        // Known before the first of them is there, so that nothing of them is forgotten in the meantime.
        let numbered: Vec<(u32, SavedWindow)> = {
            let mut kept = self.windows.kept.borrow_mut();
            parts
                .into_iter()
                .map(|part| {
                    kept.last += 1;
                    let number = kept.last;
                    kept.others.insert(number, part.clone());
                    (number, part)
                })
                .collect()
        };
        let main = cx.entity();
        cx.defer(move |cx| {
            for (number, part) in numbered {
                Self::open_beside(&main, number, Some(part), cx).detach_and_log_err(cx);
            }
        });
    }

    /// Open the window `number` beside the main one, with what `part` remembers.
    fn open_beside(
        source: &Entity<Self>,
        number: u32,
        part: Option<SavedWindow>,
        cx: &mut App,
    ) -> Task<anyhow::Result<(AnyWindowHandle, Entity<Self>)>> {
        let this = source.read(cx);
        let main = if this.is_secondary() {
            this.window_of(MAIN, cx).map(|other| other.workbench)
        } else {
            Some(source.clone())
        };
        let backend = this.backend.clone();
        let font = this.font.clone();
        let windows = Windows {
            number,
            kept: this.windows.kept.clone(),
            setup: this.windows.setup.clone(),
            bounds: part.as_ref().map_or_default(|part| part.bounds),
            split_motion: None,
            bounds_later: None,
        };
        // The connections to the hosts are those of the main window: terminals of hosts share them.
        let keeping = this.hosts.links.keeping.clone();
        let shell = this.shell.clone();
        let status_directory = this.status_directory.clone();
        let terminal = this.terminal.clone();
        let part = part.map(|part| Saved {
            workspaces: part.workspaces,
            active: part.active,
            browser: None,
            floating: None,
            windows: Vec::new(),
            cooldowns: std::collections::BTreeMap::new(),
        });
        let size = size(px(900.), px(640.));
        let bounds = if windows.bounds.bounds.is_some() {
            window_state::opened_here(windows.bounds, cx)
        } else {
            WindowBounds::centered(None, size, cx)
        };
        let options = WindowOptions {
            window_bounds: Some(bounds),
            app_id: Some("orcxide".to_owned()),
            window_background: crate::look::window_background(cx),
            titlebar: Some(TitlebarOptions {
                title: Some("orcxide".into()),
                ..TitlebarOptions::default()
            }),
            ..WindowOptions::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            let setup = windows.setup.clone();
            let secondary = cx.new(|cx| {
                Self::build(
                    part.as_ref(),
                    SpawnOptions::default(),
                    backend,
                    font.clone(),
                    window,
                    cx,
                    |new, window, cx| {
                        new.windows = windows;
                        new.hosts.links.keeping = keeping;
                        Self::follow_bounds(window, cx);
                        new.shell = shell;
                        new.status_directory = status_directory;
                        new.set_terminal(font, terminal, cx);
                        if let Some(setup) = setup {
                            setup(new, window, cx);
                        }
                        // Tidying up is done once, by the main window.
                        new.rules = crate::config::CleanupConfig::off();
                    },
                )
            });
            if let Some(main) = main {
                secondary.update(cx, |_, cx| {
                    // It goes with the main window, and is remembered to come back with it.
                    cx.observe_release_in(&main, window, |_, _, window, _| {
                        window.remove_window();
                    })
                    .detach();
                });
                main.update(cx, |_, cx| {
                    cx.observe(&secondary, |_, _, cx| cx.notify()).detach();
                });
            }
            secondary
        })
    }

    /// The files that have their tabs in the group.
    fn files_of_group(&self, path: Option<&Path>, group: Id) -> Vec<Id> {
        let workspace = self.workspaces.iter().find(|w| w.path.as_deref() == path);
        let group = workspace.and_then(|w| w.groups.get(group));
        let items = group.into_iter().flat_map(|group| &group.items);
        items
            .filter_map(|item| match item {
                Item::File(id) => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// Why what is asked to move stays.
    pub(super) fn refuses_to_move(&self, moved: &Moved, cx: &App) -> Option<String> {
        // Wherever it goes: what is typed and not saved stays with its editor.
        let unsaved = match moved {
            Moved::Workspace(of) => self
                .files
                .iter()
                .any(|file| file.workspace == *of && file.unsaved(cx)),
            Moved::Workspaces(of) => self
                .files
                .iter()
                .any(|file| of.contains(&file.workspace) && file.unsaved(cx)),
            Moved::All => !self.unsaved_files(cx).is_empty(),
            Moved::File(id) => self
                .files
                .iter()
                .any(|file| file.id == *id && file.unsaved(cx)),
            Moved::Group(of, group) => {
                let files = self.files_of_group(of.as_deref(), *group);
                let mut held = self.files.iter();
                held.any(|file| files.contains(&file.id) && file.unsaved(cx))
            }
            Moved::Tab(_) | Moved::View(..) => false,
        };
        if unsaved {
            let why = if matches!(moved, Moved::File(_)) {
                "Save the file before moving it"
            } else {
                "Save the files of the workspace before moving it"
            };
            return Some(tr(why).to_owned());
        }
        // Notes are not carried over, so they are not lost by a move.
        let noted = |file: &FileView| match moved {
            Moved::Workspace(of) => file.workspace == *of,
            Moved::Workspaces(of) => of.contains(&file.workspace),
            Moved::All => true,
            Moved::File(id) => file.id == *id,
            Moved::Group(of, group) => self
                .files_of_group(of.as_deref(), *group)
                .contains(&file.id),
            Moved::Tab(_) | Moved::View(..) => false,
        };
        if self
            .files
            .iter()
            .any(|file| noted(file) && file.has_notes(cx))
        {
            return Some(tr("Send or remove the notes on the video before moving it").to_owned());
        }
        None
    }

    /// Move a tab, a workspace or all there is to another window.
    pub(super) fn move_to_window(&mut self, moved: Moved, to: Destination, cx: &mut Context<Self>) {
        if let Some(why) = self.refuses_to_move(&moved, cx) {
            self.sidebar.problem = Some(why.into());
            cx.notify();
            return;
        }
        let source = cx.entity();
        cx.defer(move |cx| {
            Self::carry(source, moved, to, true, cx);
        });
    }

    /// Carry what is moved over, and give the number of the window it goes to; `raise` brings that window forward.
    pub(super) fn carry(
        source: Entity<Self>,
        moved: Moved,
        to: Destination,
        raise: bool,
        cx: &mut App,
    ) -> Option<u32> {
        let windows = |cx: &App| cx.try_global::<Registry>().map(|r| r.0.clone());
        let number = source.read(cx).windows.number;
        let from = windows(cx).and_then(|all| all.into_iter().find(|m| m.number == number))?;
        match to {
            Destination::Window(number) => {
                let to = windows(cx).and_then(|all| all.into_iter().find(|m| m.number == number));
                if let Some(to) = to
                    && let Some(target) = to.workbench.upgrade()
                {
                    Self::transfer(&source, from.window, &target, to.window, &moved, raise, cx);
                    return Some(number);
                }
                None
            }
            Destination::New => {
                let number = {
                    let kept = source.read(cx).windows.kept.clone();
                    let mut kept = kept.borrow_mut();
                    kept.last += 1;
                    kept.last
                };
                // It starts with nothing: what moves comes to it.
                let nothing = SavedWindow {
                    bounds: window_state::Kept::default(),
                    workspaces: Vec::new(),
                    active: 0,
                };
                let opening = Self::open_beside(&source, number, Some(nothing), cx);
                cx.spawn(async move |cx| {
                    let (window, target) = opening.await?;
                    cx.update(|cx| {
                        Self::transfer(&source, from.window, &target, window, &moved, raise, cx);
                    });
                    anyhow::Ok(())
                })
                .detach_and_log_err(cx);
                Some(number)
            }
        }
    }

    fn transfer(
        source: &Entity<Self>,
        from: AnyWindowHandle,
        target: &Entity<Self>,
        to: AnyWindowHandle,
        moved: &Moved,
        raise: bool,
        cx: &mut App,
    ) {
        let Ok(parcel) = from.update(cx, |_, _, cx| {
            source.update(cx, |this, cx| this.pack(moved, cx))
        }) else {
            return;
        };
        let _ = to.update(cx, |_, window, cx| {
            if raise {
                window.activate_window();
            }
            target.update(cx, |this, cx| this.unpack(parcel, window, cx));
        });
        let _ = from.update(cx, |_, window, cx| {
            source.update(cx, |this, cx| this.settle_after_moving(window, cx));
        });
    }

    /// Take out of this window what moves, with its programs running.
    fn pack(&mut self, moved: &Moved, cx: &mut Context<Self>) -> Vec<Packed> {
        if let Moved::File(id) = *moved {
            return self.pack_file(id, cx).into_iter().collect();
        }
        if let Moved::View(path, item) = moved {
            return self.pack_view(path.as_deref(), *item).into_iter().collect();
        }
        if let Moved::Group(path, group) = moved {
            let packed = self.pack_group(path.as_deref(), *group, cx);
            return packed.into_iter().collect();
        }
        let mut parcel = Vec::new();
        for at in 0..self.workspaces.len() {
            let path = self.workspaces[at].path.clone();
            let whole = match moved {
                Moved::Tab(_) | Moved::File(_) | Moved::View(..) | Moved::Group(..) => false,
                Moved::Workspace(of) => path == *of,
                Moved::Workspaces(of) => of.contains(&path),
                Moved::All => true,
            };
            let goes: Vec<usize> = (0..self.workspaces[at].tabs.len())
                .filter(|&index| whole || *moved == Moved::Tab(self.workspaces[at].tabs[index].id))
                .collect();
            if !whole && goes.is_empty() {
                continue;
            }
            let mut tabs = Vec::new();
            for &index in goes.iter().rev() {
                tabs.push(self.take_tab(at, index, cx));
            }
            tabs.reverse();
            let (mut files, mut asleep) = (Vec::new(), Vec::new());
            if whole {
                files = self.saved_files(path.as_deref());
                self.drop_files(|file| file.workspace == path, cx);
                asleep = std::mem::take(&mut self.workspaces[at].asleep);
                self.workspaces[at].groups = crate::groups::Groups::default();
            }
            parcel.push(Packed {
                path,
                tabs,
                files,
                asleep,
                shows_file: false,
                view: None,
                group: None,
            });
        }
        // A workspace that was never opened goes too: it is opened there.
        let named: &[Option<PathBuf>] = match moved {
            Moved::Workspace(path) => std::slice::from_ref(path),
            Moved::Workspaces(paths) => paths,
            Moved::Tab(_) | Moved::File(_) | Moved::View(..) | Moved::Group(..) | Moved::All => &[],
        };
        for path in named {
            if !parcel.iter().any(|packed| packed.path == *path) {
                parcel.push(Packed {
                    path: path.clone(),
                    tabs: Vec::new(),
                    files: Vec::new(),
                    asleep: Vec::new(),
                    shows_file: false,
                    view: None,
                    group: None,
                });
            }
        }
        parcel
    }

    /// Take the tab at `index` of the workspace at `at` out of this window, with its panes.
    fn take_tab(&mut self, at: usize, index: usize, cx: &Context<Self>) -> (Tab, Vec<(Id, Pane)>) {
        let workspace = &mut self.workspaces[at];
        let tab = workspace.tabs.remove(index);
        if index < workspace.current {
            workspace.current -= 1;
        }
        workspace.current = workspace
            .current
            .min(workspace.tabs.len().saturating_sub(1));
        let panes = tab
            .layout
            .panes()
            .into_iter()
            .filter_map(|id| {
                self.close_chat_of(id, cx);
                Some((id, self.panes.remove(&id)?))
            })
            .collect();
        (tab, panes)
    }

    /// Take the tabs of a group out of this window.
    fn pack_group(
        &mut self,
        path: Option<&Path>,
        group: Id,
        cx: &mut Context<Self>,
    ) -> Option<Packed> {
        self.sync_groups();
        let at = self
            .workspaces
            .iter()
            .position(|w| w.path.as_deref() == path)?;
        let group = self.workspaces[at].groups.get(group)?;
        let (items, front) = (group.items.clone(), group.shown);
        let saved = self.saved_files(path);
        let (mut tabs, mut files, mut order, mut shown) =
            (Vec::new(), Vec::new(), Vec::new(), None);
        for &item in &items {
            let came = match item {
                Item::Terminal(id) => {
                    let held = &self.workspaces[at].tabs;
                    let Some(index) = held.iter().position(|tab| tab.id == id) else {
                        continue;
                    };
                    tabs.push(self.take_tab(at, index, cx));
                    InGroup::Terminal(id)
                }
                Item::File(id) => {
                    let held = self.files.iter().find(|file| file.id == id);
                    let Some(of) = held.map(|file| file.path.clone()) else {
                        continue;
                    };
                    files.extend(saved.iter().find(|file| file.path == of).cloned());
                    self.drop_files(|file| file.id == id, cx);
                    InGroup::File(of)
                }
                Item::Diff | Item::Graph | Item::Browser | Item::Emulator => InGroup::View(item),
            };
            if front == Some(item) {
                shown = Some(order.len());
            }
            order.push(came);
        }
        let next = self.workspaces[at]
            .groups
            .retain(|item| !items.contains(&item));
        if at == self.active {
            if let Some(next) = next {
                self.bring_forward(next);
            }
            if self.front_item().is_some_and(|item| items.contains(&item)) {
                self.overlay = None;
            }
        }
        Some(Packed {
            path: path.map(Path::to_path_buf),
            tabs,
            files,
            asleep: Vec::new(),
            shows_file: false,
            view: None,
            group: Some(PackedGroup { tabs: order, shown }),
        })
    }

    /// Take the tab of the diffs or of the graph out of this window.
    fn pack_view(&mut self, path: Option<&Path>, item: Item) -> Option<Packed> {
        self.sync_groups();
        let at = self
            .workspaces
            .iter()
            .position(|w| w.path.as_deref() == path)?;
        let next = self.workspaces[at].groups.retain(|other| other != item);
        if at == self.active {
            if let Some(next) = next {
                self.bring_forward(next);
            }
            if self.front_item() == Some(item) {
                self.overlay = None;
            }
        }
        Some(Packed {
            path: path.map(Path::to_path_buf),
            tabs: Vec::new(),
            files: Vec::new(),
            asleep: Vec::new(),
            shows_file: false,
            view: Some(item),
            group: None,
        })
    }

    /// Take the tab of one file, which has nothing unsaved, out of this window.
    fn pack_file(&mut self, id: Id, cx: &mut Context<Self>) -> Option<Packed> {
        let file = self.files.iter().find(|file| file.id == id)?;
        let (path, workspace) = (file.path.clone(), file.workspace.clone());
        let mut files = self.saved_files(workspace.as_deref());
        files.retain(|file| file.path == path);
        self.drop_files(|file| file.id == id, cx);
        Some(Packed {
            path: workspace,
            tabs: Vec::new(),
            files,
            asleep: Vec::new(),
            shows_file: true,
            view: None,
            group: None,
        })
    }

    /// Put into this window what came from another.
    fn unpack(&mut self, parcel: Vec<Packed>, window: &mut Window, cx: &mut Context<Self>) {
        let mut shown = None;
        let mut shown_file = None;
        let mut shown_view = None;
        let mut shown_group = None;
        for packed in parcel {
            let at = self.workspace_of(packed.path.clone());
            let came = !packed.tabs.is_empty();
            let mut renumbered = HashMap::new();
            for (mut tab, panes) in packed.tabs {
                let mut numbers = HashMap::new();
                for (was, pane) in panes {
                    let id = self.next_id();
                    self.adopt(id, pane, window, cx);
                    numbers.insert(was, id);
                }
                let mut splits = Vec::new();
                for _ in 0..numbers.len() {
                    splits.push(self.next_id());
                }
                let Some(layout) = tab
                    .layout
                    .renumbered(&mut |pane| numbers.get(&pane).copied(), &mut || {
                        splits.pop().unwrap_or_default()
                    })
                else {
                    continue;
                };
                let was = tab.id;
                tab.id = self.next_id();
                renumbered.insert(was, tab.id);
                tab.active = numbers
                    .get(&tab.active)
                    .copied()
                    .unwrap_or_else(|| layout.panes()[0]);
                tab.layout = layout;
                self.workspaces[at].current = self.workspaces[at].tabs.len();
                self.workspaces[at].tabs.push(tab);
            }
            let mut reopened = HashMap::new();
            for file in &packed.files {
                let id = self.reopen_file(at, &file.path, file.preview, window, cx);
                reopened.insert(file.path.clone(), id);
                self.restore_pin(id, file.pinned);
                self.restore_untitled(id, file);
                if packed.shows_file {
                    shown_file = Some((at, id));
                }
            }
            self.workspaces[at].asleep.extend(packed.asleep);
            if let Some(group) = packed.group {
                let mut items = Vec::new();
                let mut front = None;
                for (place, tab) in group.tabs.into_iter().enumerate() {
                    let item = match tab {
                        InGroup::Terminal(was) => {
                            renumbered.get(&was).map(|&id| Item::Terminal(id))
                        }
                        InGroup::File(path) => reopened.get(&path).map(|&id| Item::File(id)),
                        InGroup::View(item) => Some(item),
                    };
                    let Some(item) = item else {
                        continue;
                    };
                    if group.shown == Some(place) {
                        front = Some(item);
                    }
                    items.push(item);
                }
                shown_group = Some((at, items, front));
            } else if let Some(item) = packed.view {
                shown_view = Some((at, item));
            } else if !packed.shows_file && (came || shown.is_none()) {
                shown = Some(packed.path);
            }
        }
        if let Some(path) = shown {
            self.show_workspace(path, window, cx);
            self.sync_groups();
            if let Some(index) = self.tab().map(|_| self.workspace().current) {
                self.show_tab(index, window, cx);
            }
        }
        // Not `show_workspace`: that would open a shell beside the file.
        if let Some((at, id)) = shown_file {
            self.active = at;
            self.sidebar.reveal();
            self.refresh_side(window, cx);
            self.show_file_tab(id, window, cx);
        }
        if let Some((at, item)) = shown_view {
            self.active = at;
            self.sidebar.reveal();
            self.refresh_side(window, cx);
            self.go_to_item(item, window, cx);
        }
        if let Some((at, items, front)) = shown_group {
            self.arrive_as_group(at, &items, front, window, cx);
        }
        self.remember();
        cx.notify();
    }

    /// Give the tabs that came from a group a group of their own, at the right of what the workspace has here.
    fn arrive_as_group(
        &mut self,
        at: usize,
        items: &[Item],
        front: Option<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = at;
        self.overlay = None;
        self.cleanup = None;
        self.sidebar.reveal();
        self.sync_groups();
        let groups = &mut self.workspaces[at].groups;
        for &item in items {
            groups.add(item);
        }
        let other = groups
            .iter()
            .find(|group| group.items.iter().any(|item| !items.contains(item)))
            .map(|group| group.id);
        let mut rest = items.iter().copied();
        let own = match (other, rest.next()) {
            (Some(beside), Some(first)) => {
                groups.split(first, beside, Side::Right);
                groups.of(first)
            }
            (None, Some(first)) => {
                let own = groups.of(first);
                if let Some(own) = own {
                    groups.place(first, own, 0);
                }
                own
            }
            (_, None) => None,
        };
        if let Some(own) = own {
            for (place, item) in rest.enumerate() {
                groups.place(item, own, place + 1);
            }
        }
        if let Some(front) = front {
            groups.show(front);
        }
        self.pins_first();
        self.order_tabs();
        self.refresh_side(window, cx);
        if let Some(front) = front.or_else(|| items.first().copied()) {
            self.go_to_item(front, window, cx);
        }
        self.ready_views(window, cx);
    }

    /// Make a pane of another window one of this.
    fn adopt(&mut self, id: Id, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        let workbench = cx.weak_entity();
        let (font, terminal) = (self.font.clone(), self.terminal.clone());
        pane.view.update(cx, |view, cx| {
            view.rehome(window, cx);
            view.configure(font, terminal, cx);
            view.menu_known = Some(Self::pane_facts(workbench.clone(), id));
            view.menu_extra = Some(Self::quick_pane_menu(workbench));
        });
        let events = cx.subscribe_in(&pane.view, window, move |this, _, event, window, cx| {
            this.pane_event(id, event.clone(), window, cx);
        });
        let pane = Pane {
            _events: events,
            ..pane
        };
        self.panes.insert(id, pane);
    }

    /// Show something else when what was shown went, and close a window that is not the main one and is empty.
    fn settle_after_moving(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.workspace().path.clone();
        if self.tab().is_none() && !self.holds(here.as_deref()) {
            let other = self
                .workspaces
                .iter()
                .position(|w| !w.tabs.is_empty())
                .map(|at| self.workspaces[at].path.clone());
            if let Some(path) = other {
                self.show_workspace(path, window, cx);
            } else if self.is_secondary() && self.is_empty_window() {
                self.leave(window, cx);
                return;
            } else if !self.is_secondary() {
                self.enter_workspace(None);
                if self.workspace().tabs.is_empty() {
                    let shell = self.new_shell();
                    self.open_tab(shell, None, window, cx);
                }
            }
        }
        self.sync_groups();
        self.focus_active(window, cx);
        self.remember();
        cx.notify();
    }

    /// Whether no tab of any kind is left in the window.
    pub(super) fn is_empty_window(&self) -> bool {
        self.files.is_empty() && !self.workspaces.iter().any(Self::has_tabs)
    }

    /// Close this window, which is not the main one and has nothing left.
    pub(super) fn leave(&self, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.windows.number;
        self.windows.kept.borrow_mut().others.remove(&number);
        cx.default_global::<Registry>()
            .0
            .retain(|m| m.number != number);
        // The main window writes what is left of the layout, without this one.
        if let Some(main) = self.window_of(MAIN, cx) {
            cx.defer(move |cx| {
                main.workbench.update(cx, |this, cx| {
                    this.remember();
                    cx.notify();
                });
            });
        }
        window.remove_window();
    }

    /// What closing a window that is not the main one does: its tabs go back there, running as they were.
    pub(super) fn give_back(&mut self, cx: &mut Context<Self>) {
        self.move_to_window(Moved::All, Destination::Window(MAIN), cx);
    }

    /// Whether another window has a file, of this machine or of a host, that is not saved; it is then asked about it.
    pub(super) fn others_keep_the_window(&self, cx: &mut Context<Self>) -> bool {
        let Some(other) = self.other_windows(cx).into_iter().find(|other| {
            let other = other.workbench.read(cx);
            !other.unsaved_files(cx).is_empty() || !other.unsaved_on_hosts(cx).is_empty()
        }) else {
            return false;
        };
        cx.defer(move |cx| {
            let _ = other.window.update(cx, |_, window, cx| {
                window.activate_window();
                other.workbench.update(cx, |this, cx| {
                    this.may_close_window(window, cx);
                });
            });
        });
        true
    }

    pub(super) const fn number(&self) -> u32 {
        self.windows.number
    }

    /// Bring the window of the number to the front.
    pub(super) fn show_window(&self, number: u32, cx: &mut Context<Self>) {
        let Some(other) = self.window_of(number, cx) else {
            return;
        };
        cx.defer(move |cx| {
            let _ = other
                .window
                .update(cx, |_, window, _| window.activate_window());
        });
    }

    /// The names of the workspaces of another window, by which it is told apart.
    fn window_name(&self, other: &Other, cx: &App) -> String {
        if other.number == MAIN {
            return tr("Main Window").to_owned();
        }
        self.name_of_held(other.workbench.read(cx))
    }

    /// What a window is called by what `held` shows.
    pub(super) fn name_of_held(&self, held: &Self) -> String {
        let mut names = held
            .workspaces
            .iter()
            .filter(|w| held.holds(w.path.as_deref()))
            .map(|w| {
                w.path
                    .as_deref()
                    .map_or_else(|| tr("Terminals").to_owned(), |p| self.workspace_name(p))
            });
        let first = names.next().unwrap_or_else(|| tr("Terminals").to_owned());
        let more = names.count();
        if more == 0 {
            first
        } else {
            trf("{} and {} more", &[&first, &more.to_string()])
        }
    }

    /// The windows something can be moved to, with their names.
    pub(super) fn destinations(&self, cx: &App) -> Vec<(u32, String)> {
        self.other_windows(cx)
            .iter()
            .map(|other| (other.number, self.window_name(other, cx)))
            .collect()
    }

    /// The entries of the menu of a workspace that move it to another window.
    pub(super) fn window_entries(
        workbench: &WeakEntity<Self>,
        path: &Path,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        if let Some(other) = this.elsewhere(path, cx) {
            let (shown, back) = (path.to_owned(), path.to_owned());
            let number = other.number;
            let menu = menu.item(entry(workbench, "Show Window", move |this, window, cx| {
                this.show_workspace(Some(shown.clone()), window, cx);
            }));
            if number == MAIN || this.is_secondary() {
                return menu;
            }
            return menu.item(entry(
                workbench,
                "Move to Main Window",
                move |this, _, cx| {
                    this.bring_back(number, back.clone(), cx);
                },
            ));
        }
        let destinations = this.destinations(cx);
        let moved = Moved::Workspace(Some(path.to_owned()));
        let new = moved.clone();
        let menu = menu.item(entry(
            workbench,
            "Open in New Window",
            move |this, _, cx| {
                this.move_to_window(new.clone(), Destination::New, cx);
            },
        ));
        Self::destination_entries(workbench, moved, destinations, menu, window, cx)
    }

    /// The entries of the menu of a project for windows: its workspaces go to one of their own, or come back.
    pub(super) fn project_window_entries(
        workbench: &WeakEntity<Self>,
        repository: &Path,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let paths = this.paths_of(repository);
        let away: Vec<Other> = paths
            .iter()
            .filter_map(|path| this.elsewhere(path, cx))
            .collect();
        // All of it that is open is in other windows.
        if !away.is_empty() && !paths.iter().any(|path| this.holds(Some(path))) {
            let path = paths
                .iter()
                .find(|p| this.elsewhere(p, cx).is_some())
                .cloned();
            let menu =
                menu.separator()
                    .item(entry(workbench, "Show Window", move |this, window, cx| {
                        if let Some(path) = path.clone() {
                            this.show_workspace(Some(path), window, cx);
                        }
                    }));
            if this.is_secondary() {
                return menu;
            }
            let at = repository.to_owned();
            return menu.item(entry(
                workbench,
                "Move to Main Window",
                move |this, _, cx| this.bring_project_back(&at, cx),
            ));
        }
        let at = repository.to_owned();
        let menu = menu.separator().item(entry(
            workbench,
            "Open Project in New Window",
            move |this, window, cx| this.open_project_window(&at, window, cx),
        ));
        let destinations = this.destinations(cx);
        let held: Vec<Option<PathBuf>> = paths
            .into_iter()
            .filter(|path| this.holds(Some(path)))
            .map(Some)
            .collect();
        if held.is_empty() {
            return menu;
        }
        Self::destination_entries(
            workbench,
            Moved::Workspaces(held),
            destinations,
            menu,
            window,
            cx,
        )
    }

    fn paths_of(&self, repository: &Path) -> Vec<PathBuf> {
        let projects = self.sidebar.projects.iter();
        projects
            .filter(|p| p.repository.path == repository)
            .flat_map(|p| p.worktrees.iter().map(|w| w.path.clone()))
            .collect()
    }

    /// Move what this window has open of the project to a new one; without anything open, its primary checkout.
    pub(super) fn open_project_window(
        &mut self,
        repository: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.paths_of(repository);
        let mut held: Vec<Option<PathBuf>> = paths
            .iter()
            .filter(|path| self.holds(Some(path)))
            .cloned()
            .map(Some)
            .collect();
        if held.is_empty() {
            let Some(primary) = paths.into_iter().next() else {
                return;
            };
            self.show_workspace(Some(primary.clone()), window, cx);
            held.push(Some(primary));
        }
        self.move_to_window(Moved::Workspaces(held), Destination::New, cx);
    }

    /// Have the other windows give the workspaces of the project back to this one, the main one.
    fn bring_project_back(&self, repository: &Path, cx: &mut Context<Self>) {
        for path in self.paths_of(repository) {
            if let Some(other) = self.elsewhere(&path, cx) {
                self.bring_back(other.number, path, cx);
            }
        }
    }

    /// What `orcxide open --new-window` names: the window that already holds it comes to the front, else it gets one.
    pub(super) fn open_claimed(
        &mut self,
        claim: Claim,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = match claim {
            Claim::Project(repository) => {
                window.activate_window();
                self.open_project_window(&repository, window, cx);
                return;
            }
            Claim::Workspace(path) | Claim::Bot(path) => path,
        };
        if let Some(other) = self.elsewhere(&path, cx) {
            let _ = other
                .window
                .update(cx, |_, window, _| window.activate_window());
            return;
        }
        window.activate_window();
        self.move_to_window(Moved::Workspace(Some(path)), Destination::New, cx);
    }

    /// The entries of the menu of a tab that move it to another window.
    pub(super) fn moved_entries(
        workbench: &WeakEntity<Self>,
        moved: Moved,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let held = this.read(cx);
        let destinations = held.destinations(cx);
        let group = matches!(moved, Moved::Group(..));
        let words = if group {
            ("Move Group to New Window", "Move Group to Window")
        } else {
            ("Move to New Window", "Move to Window")
        };
        let menu = if held.would_only_change_windows(&moved) {
            menu
        } else {
            let moved = moved.clone();
            menu.item(entry(workbench, words.0, move |this, _, cx| {
                this.move_to_window(moved.clone(), Destination::New, cx);
            }))
        };
        Self::submenu_of_windows(workbench, words.1, moved, destinations, menu, window, cx)
    }

    /// Whether what moves is all that a window beside the main one has: a new window would only take its place.
    pub(super) fn would_only_change_windows(&self, moved: &Moved) -> bool {
        if !self.is_secondary() {
            return false;
        }
        let groups = self.workspaces.iter().filter(|w| Self::has_tabs(w));
        let terminals: usize = self.workspaces.iter().map(|w| w.tabs.len()).sum();
        let views = self.workspaces.iter().flat_map(|w| {
            let items = w.groups.iter().flat_map(|group| &group.items);
            items.filter(|item| item.is_view())
        });
        match moved {
            Moved::Group(..) => groups.count() <= 1 && !self.workspace().groups.is_split(),
            _ => terminals + views.count() + self.files.len() <= 1,
        }
    }

    pub(super) fn destination_entries(
        workbench: &WeakEntity<Self>,
        moved: Moved,
        destinations: Vec<(u32, String)>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let label = "Move to Window";
        Self::submenu_of_windows(workbench, label, moved, destinations, menu, window, cx)
    }

    fn submenu_of_windows(
        workbench: &WeakEntity<Self>,
        label: &'static str,
        moved: Moved,
        destinations: Vec<(u32, String)>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        if destinations.is_empty() {
            return menu;
        }
        let workbench = workbench.clone();
        menu.submenu(tr(label), window, cx, move |mut menu, _, _| {
            for (number, name) in &destinations {
                let (number, moved, workbench) = (*number, moved.clone(), workbench.clone());
                menu = menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                    let moved = moved.clone();
                    let _ = workbench.update(cx, |this, cx| {
                        this.move_to_window(moved, Destination::Window(number), cx);
                    });
                }));
            }
            menu
        })
    }

    /// Have the window `number` give a workspace back to this one, the main one.
    pub(super) fn bring_back(&self, number: u32, path: PathBuf, cx: &mut Context<Self>) {
        let Some(other) = self.window_of(number, cx) else {
            return;
        };
        cx.defer(move |cx| {
            other.workbench.update(cx, |this, cx| {
                this.move_to_window(Moved::Workspace(Some(path)), Destination::Window(MAIN), cx);
            });
        });
    }
}
