// The Agent Dashboard, its entry in the sidebar, what its cards are made of and the window it can be taken out into
// follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/dashboard/AgentDashboardDrawer.tsx
//   src/renderer/src/components/dashboard/snapshot/build-dashboard-snapshot.ts
//   src/renderer/src/components/dashboard/snapshot/dashboard-snapshot-card.ts
//   src/renderer/src/components/dashboard/sidebar/AgentDashboardSidebarEntry.tsx
//   src/renderer/src/components/dashboard/navigation/reveal-dashboard-agent.ts
//   src/main/window/dashboard-popout-window.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agents of all workspaces by state: a drawer over the panes, or a window of its own.

mod board;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_protocol::SessionId;

use super::Workbench;
use super::details::name_of;
use crate::config::{DashboardConfig, DashboardMode};
use crate::dashboard::{Bucket, Card};
use crate::i18n::tr;
use crate::layout::Id;
use crate::said::{Said, first_request, last_request};
use crate::status::Status;
use crate::window_state;

pub(super) use board::AgentBoard;
pub use board::bind_keys;
pub(super) use board::keys::ToggleDashboard;

/// What the root of the window adds to its key context while the drawer is open.
pub(super) const OPEN_CONTEXT: &str = "DashboardOpen";

/// The size of the window of the dashboard, and the least it can have, as in Orca.
const POPOUT: (f32, f32) = (960., 720.);

/// The window of its own as it was left, or else in the middle of the screen.
fn popout_bounds(kept: Option<&Path>, size: Size<Pixels>, cx: &App) -> WindowBounds {
    let kept = kept.map_or_default(window_state::read);
    if kept.bounds.is_some() {
        window_state::opened_here(kept, cx)
    } else {
        WindowBounds::centered(None, size, cx)
    }
}
const LEAST: (f32, f32) = (480., 360.);

/// What a card is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Pane(Id),
    /// A worker whose terminal no tab shows.
    Worker(SessionId),
    /// A pane of the window of this number.
    Away(u32, Id),
}

#[derive(Default)]
pub(super) struct Dashboard {
    pub(super) config: DashboardConfig,
    drawer: Option<Entity<AgentBoard>>,
    popout: Option<AnyWindowHandle>,
    /// Where the size and place of that window are kept.
    window_file: Option<PathBuf>,
    /// Read with the statuses, so that drawing reads no files.
    pub(super) cards: Vec<Card<Key>>,
}

/// The seconds since 1970 at which a file was last written.
fn written(file: &Path) -> Option<u64> {
    let time = file.metadata().ok()?.modified().ok()?;
    Some(time.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// When a status file was made, which its name tells.
fn made(file: &Path) -> u64 {
    let name = file.file_name().and_then(|name| name.to_str());
    let nanos = name.and_then(|name| name.split('-').next()?.parse::<u128>().ok());
    nanos.map_or(0, |nanos| {
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(0)).as_secs()
    })
}

/// What an agent asks: its question, or the tool it wants to run.
fn asked(said: Option<&Said>) -> Option<String> {
    match said? {
        Said::Question(text) => Some(text.clone()),
        Said::Tool { name, input } if input.is_empty() => Some(name.clone()),
        Said::Tool { name, input } => Some(format!("{name}: {input}")),
        Said::Reply(_) => None,
    }
}

/// The part of a card that the files of its agent tell.
struct Told {
    task: Option<String>,
    asked: Option<String>,
    answered: Option<String>,
    ask: Option<String>,
    subagents: Vec<String>,
    started: u64,
    quiet: u64,
}

fn told(file: Option<&Path>, status: Status, now: u64) -> Told {
    let said = file.and_then(Said::read);
    Told {
        task: file.and_then(first_request),
        asked: file.and_then(last_request),
        answered: match &said {
            Some(Said::Reply(text)) => Some(text.clone()),
            _ => None,
        },
        ask: (status == Status::Waiting)
            .then(|| asked(said.as_ref()))
            .flatten(),
        subagents: file.map_or_default(|file| {
            let running = crate::subagents::running(file).into_iter();
            running.map(|one| one.name()).collect()
        }),
        started: file.map_or(0, made),
        quiet: file
            .and_then(written)
            .map_or(0, |at| now.saturating_sub(at)),
    }
}

/// Where a workspace is listed: its project, its name, where its work stands and its pull request.
struct Place {
    project: String,
    workspace: String,
    stage: Option<String>,
    review: Option<(u64, crate::dashboard::Review)>,
}

impl Workbench {
    /// Keep the size and place of the window of its own in `file`.
    pub fn set_dashboard_window_file(&mut self, file: PathBuf) {
        self.dashboard.window_file = Some(file);
    }

    pub fn set_dashboard(&mut self, config: DashboardConfig, cx: &mut Context<Self>) {
        // There is one dashboard, of the main window, with the agents of all.
        if self.is_secondary() {
            return;
        }
        self.dashboard.config = config;
        if !config.enabled {
            self.dashboard.drawer = None;
            self.dashboard.cards.clear();
            if let Some(popout) = self.dashboard.popout.take() {
                // Not from inside of that window, which may be what changed the setting.
                cx.defer(move |cx| {
                    let _ = popout.update(cx, |_, window, _| window.remove_window());
                });
            }
        }
        self.read_dashboard(cx);
        cx.notify();
    }

    fn place_of(&self, path: Option<&PathBuf>) -> Place {
        let found = path.and_then(|path| {
            self.sidebar.projects.iter().find_map(|project| {
                let worktree = project.worktrees.iter().find(|w| &w.path == path)?;
                Some((project, worktree))
            })
        });
        if let Some((project, worktree)) = found {
            let details = project.details.get(&worktree.path);
            return Place {
                project: project.repository.name.clone(),
                workspace: name_of(project, worktree),
                stage: Some(
                    self.prefs
                        .board
                        .name_of(details.map_or_default(|d| d.status)),
                ),
                review: self.review_of(&project.repository.path, worktree),
            };
        }
        let bot = self.bot_of(path.map(PathBuf::as_path));
        let folder = path
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned());
        Place {
            project: bot.as_ref().map_or_default(|_| tr("Bots").to_owned()),
            workspace: bot
                .map(|bot| bot.name)
                .or(folder)
                .unwrap_or_else(|| tr("Terminals").to_owned()),
            stage: None,
            review: None,
        }
    }

    /// The agents of every workspace, and the workers whose terminals no tab shows.
    fn dashboard_cards(&self, cx: &App) -> Vec<Card<Key>> {
        let now = super::now();
        let mut cards = Vec::new();
        let mut shown = HashSet::new();
        for workspace in &self.workspaces {
            let place = self.place_of(workspace.path.as_ref());
            for tab in &workspace.tabs {
                for id in tab.layout.panes() {
                    let Some(pane) = self.panes.get(&id) else {
                        continue;
                    };
                    shown.extend(pane.session);
                    let Some(status) = pane.status else {
                        continue;
                    };
                    let started_here = tab.status_file == pane.status_file;
                    let agent = pane
                        .recognised
                        .or_else(|| tab.agent.as_deref()?.split(':').next())
                        .map_or_else(String::new, super::presence::name_of);
                    let agent = if agent.is_empty() {
                        tab.name
                            .clone()
                            .filter(|_| started_here)
                            .unwrap_or_else(|| tr("An agent").to_owned())
                    } else {
                        agent
                    };
                    let title = pane.view.read(cx).title().to_owned();
                    let conversation = tab
                        .custom_title
                        .clone()
                        .or_else(|| Some(title).filter(|t| !t.is_empty() && *t != agent));
                    let told = told(pane.status_file.as_deref(), status, now);
                    let resting = matches!(status, Status::Done | Status::Failed);
                    cards.push(Card {
                        key: Key::Pane(id),
                        agent,
                        bucket: Bucket::of(status, told.quiet),
                        status,
                        monitoring: crate::monitoring::while_working(
                            status,
                            pane.status_file.as_deref(),
                        )
                        .is_some(),
                        conversation,
                        task: told.task,
                        asked: told.asked,
                        answered: told.answered,
                        ask: told.ask,
                        project: place.project.clone(),
                        workspace: place.workspace.clone(),
                        stage: place.stage.clone(),
                        review: place.review,
                        subagents: told.subagents,
                        started: told.started,
                        finished: pane.since.filter(|_| resting),
                        changed: pane.since.unwrap_or(told.started),
                        unseen: tab.unread,
                    });
                }
            }
        }
        for worker in self.workers() {
            let Some(session) = worker.terminal.filter(|s| !shown.contains(s)) else {
                continue;
            };
            let place = self.place_of(Some(&PathBuf::from(&worker.directory)));
            let status = worker.status;
            cards.push(Card {
                key: Key::Worker(session),
                agent: worker.agent,
                bucket: Bucket::of(status, 0),
                status,
                monitoring: false,
                conversation: Some(worker.title),
                task: None,
                asked: None,
                answered: None,
                ask: None,
                project: place.project,
                workspace: place.workspace,
                stage: place.stage.clone(),
                review: place.review,
                subagents: Vec::new(),
                started: 0,
                finished: None,
                changed: 0,
                unseen: false,
            });
        }
        cards
    }

    /// The cards of this window and of those beside it.
    fn all_cards(&self, cx: &App) -> Vec<Card<Key>> {
        let mut cards = self.dashboard_cards(cx);
        for other in self.other_windows(cx) {
            let theirs = other.workbench.read(cx).dashboard_cards(cx);
            // Their workers are those of this window too.
            cards.extend(theirs.into_iter().filter_map(|mut card| {
                let Key::Pane(id) = card.key else {
                    return None;
                };
                card.key = Key::Away(other.number, id);
                Some(card)
            }));
        }
        cards
    }

    /// Read the cards again, while there is a dashboard.
    pub(super) fn read_dashboard(&mut self, cx: &mut Context<Self>) {
        if !self.dashboard.config.enabled {
            return;
        }
        let cards = self.all_cards(cx);
        if cards != self.dashboard.cards {
            self.dashboard.cards = cards;
            cx.notify();
        }
    }

    /// Open the dashboard where the settings say, or close the drawer.
    pub(super) fn toggle_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dashboard.config.enabled {
            return;
        }
        if self.dashboard.config.mode == DashboardMode::Popout {
            self.pop_out_dashboard(window, cx);
        } else if self.dashboard.drawer.is_some() {
            self.close_dashboard(window, cx);
        } else {
            // One board at a time: the workspace board, and the pages, give way.
            self.overlay = None;
            self.cleanup = None;
            self.read_dashboard(cx);
            let workbench = cx.weak_entity();
            let main = window.window_handle();
            self.dashboard.drawer =
                Some(cx.new(|cx| AgentBoard::new(workbench, main, false, window, cx)));
            self.focus_active(window, cx);
        }
    }

    pub(super) fn close_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dashboard.drawer.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub(super) const fn dashboard_drawer(&self) -> Option<&Entity<AgentBoard>> {
        self.dashboard.drawer.as_ref()
    }

    /// The drawer gives way to what takes the place of the terminals.
    pub(super) fn drop_dashboard_under_a_page(&mut self) {
        if self.overlay.is_some() || self.cleanup.is_some() || self.sidebar.hidden {
            self.dashboard.drawer = None;
        }
    }

    /// Show the window of the dashboard, the one that is there when there is one.
    pub(super) fn pop_out_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_dashboard(window, cx);
        let workbench = cx.weak_entity();
        let entity = cx.entity();
        let main = window.window_handle();
        let open = self.dashboard.popout;
        let kept = self.dashboard.window_file.clone();
        self.read_dashboard(cx);
        cx.defer(move |cx| {
            if let Some(open) = open
                && open
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok()
            {
                return;
            }
            let size = size(px(POPOUT.0), px(POPOUT.1));
            let options = WindowOptions {
                app_id: Some("orcxide".to_owned()),
                titlebar: Some(TitlebarOptions {
                    title: Some(tr("orcxide Agent Dashboard").into()),
                    ..TitlebarOptions::default()
                }),
                window_bounds: Some(popout_bounds(kept.as_deref(), size, cx)),
                window_min_size: Some(gpui_kit::size(px(LEAST.0), px(LEAST.1))),
                ..WindowOptions::default()
            };
            let opened = gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title(tr("orcxide Agent Dashboard"));
                cx.new(|cx| {
                    if let Some(kept) = kept {
                        window_state::follow(kept, window, cx);
                    }
                    AgentBoard::new(workbench, main, true, window, cx)
                })
            });
            cx.spawn(async move |cx| {
                if let Ok((handle, _)) = opened.await {
                    entity.update(cx, |this, _| this.dashboard.popout = Some(handle));
                }
            })
            .detach();
        });
    }

    #[cfg(test)]
    pub(super) const fn dashboard_popout(&self) -> Option<AnyWindowHandle> {
        self.dashboard.popout
    }

    /// The terminal of a card, when a tab shows it.
    pub(super) fn dashboard_view(
        &self,
        key: Key,
        cx: &App,
    ) -> Option<Entity<crate::terminal_view::TerminalView>> {
        match key {
            Key::Away(number, id) => self.window_of(number, cx).and_then(|other| {
                let other = other.workbench.read(cx);
                other.dashboard_view(Key::Pane(id), cx)
            }),
            Key::Pane(id) => self.panes.get(&id).map(|pane| pane.view.clone()),
            Key::Worker(_) => None,
        }
    }

    /// The user looked at the agent of a card.
    pub(super) fn ack_agent(&mut self, key: Key, cx: &mut Context<Self>) {
        if let Key::Away(number, id) = key {
            if let Some(other) = self.window_of(number, cx) {
                cx.defer(move |cx| {
                    other.workbench.update(cx, |this, cx| {
                        this.ack_agent(Key::Pane(id), cx);
                    });
                });
            }
            return;
        }
        let Key::Pane(pane) = key else {
            return;
        };
        let tabs = self.workspaces.iter_mut().flat_map(|w| &mut w.tabs);
        for tab in tabs.filter(|tab| tab.layout.panes().contains(&pane)) {
            tab.unread = false;
        }
        self.count_unread(cx);
        self.read_dashboard(cx);
        cx.notify();
    }

    /// Go to the pane of an agent.
    pub(super) fn reveal_agent(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.dashboard.drawer = None;
        match key {
            Key::Pane(pane) => {
                let found = self.workspaces.iter().find_map(|w| {
                    let index = w
                        .tabs
                        .iter()
                        .position(|t| t.layout.panes().contains(&pane))?;
                    Some((w.path.clone(), index))
                });
                if let Some((path, index)) = found {
                    self.show_workspace(path, window, cx);
                    if let Some(tab) = self.workspace_mut().tabs.get_mut(index) {
                        tab.active = pane;
                        tab.zoomed = false;
                    }
                    self.show_tab(index, window, cx);
                }
            }
            Key::Worker(session) => self.show_worker(session, window, cx),
            Key::Away(number, id) => {
                if let Some(other) = self.window_of(number, cx) {
                    cx.defer(move |cx| {
                        let _ = other.window.update(cx, |_, window, cx| {
                            window.activate_window();
                            other.workbench.update(cx, |this, cx| {
                                this.reveal_agent(Key::Pane(id), window, cx);
                            });
                        });
                    });
                }
            }
        }
        cx.notify();
    }

    /// The row of the sidebar that opens the dashboard, with how many agents are in each state.
    pub(super) fn dashboard_entry(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.dashboard.config.enabled {
            return None;
        }
        let show_idle = self.dashboard.config.show_idle;
        let counts = Bucket::ALL.into_iter().filter_map(|bucket| {
            let count = self
                .dashboard
                .cards
                .iter()
                .filter(|card| card.bucket == bucket)
                .count();
            (count > 0 && (bucket != Bucket::Idle || show_idle)).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .debug_selector(move || format!("dashboard-count-{bucket:?}-{count}"))
                    .child(board::dot(bucket, cx))
                    .child(count.to_string())
            })
        });
        Some(
            div()
                .id("dashboard-entry")
                .debug_selector(|| "dashboard-entry".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .mx_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .when(self.dashboard.drawer.is_some(), |row| {
                    row.bg(cx.theme().sidebar_accent)
                })
                .child(Icon::new(IconName::LayoutDashboard).size_4())
                .child(div().flex_1().child(tr("Agent Dashboard")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .children(counts),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_dashboard(window, cx)))
                .into_any_element(),
        )
    }
}
