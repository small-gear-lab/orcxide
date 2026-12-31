// The chats and workers under a bot in the sidebar follow Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/bots/BotSidebarChats.tsx
//   src/renderer/src/components/bots/BotChatOriginIcon.tsx
//   src/renderer/src/components/bots/use-bot-sidebar-older-chats.ts
//   src/shared/bots/bot-sidebar-tree.ts and bot-chat-tree.ts (order, folds and paging)
// and, at commit 544803b9c, the workspaces nested under a worker's:
//   src/renderer/src/components/sidebar/AttachedWorktreeCards.tsx
//   src/shared/bots/work/bot-line-lanes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Under each bot: its Home Chat, its other open chats, and the workspaces of the workers each of them started.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{AGENTS, Bot, ChatNotes, HomeChat, WorkerPart};

use super::bot_chats::DELETED;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::listing::lineage_key;
use super::project_icon::project_badge;
use super::sidebar::badge_of;
use super::sidebar_menu::entry;
use super::{Backend, Workbench, age, now};
use crate::automations::Outcome;
use crate::cli::handover::Why;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::status::{Status, session_file};

/// How many workers of a chat are listed before "Show more": those that run, those that do not, and each step.
const RUNNING_SHOWN: usize = 5;
const FINISHED_SHOWN: usize = 2;
const STEP: usize = 8;
/// A chat that settled this long ago is older; two or more of them are folded away.
const DAY: i64 = 24 * 60 * 60;
const OLDER_MIN: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    Home,
    Automation,
    Side,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChatRow {
    origin: Origin,
    pub(super) name: String,
    /// Where its terminal reports, which tells its tab from the others.
    tab: Option<PathBuf>,
    status: Option<Status>,
    /// The conversation of its agent, when the agent has told of it.
    session: Option<String>,
    unread: bool,
    /// When its agent last told of itself.
    at: Option<i64>,
    workers: Vec<WorkerRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkerRow {
    directory: PathBuf,
    name: String,
    /// None: nothing runs there.
    status: Option<Status>,
    /// A worker of the bot, not only a workspace nested under one.
    own: bool,
    /// The workspaces nested under this one.
    under: Vec<Self>,
}

impl WorkerRow {
    /// This line and all nested under it.
    fn all(&self) -> Vec<&Self> {
        let under = self.under.iter().flat_map(Self::all);
        std::iter::once(self).chain(under).collect()
    }
}

/// A chat that its menu can delete.
#[derive(Clone)]
struct ChatGone {
    folder: String,
    name: String,
    tab: Option<PathBuf>,
    session: Option<String>,
}

/// The dots of a chat's row, shown under the mouse.
fn chat_dots(
    selector: String,
    group: SharedString,
    menu: impl Fn(PopupMenu) -> PopupMenu + 'static,
) -> Div {
    div()
        .flex_none()
        .opacity(0.)
        .group_hover(group, |dots| dots.opacity(1.))
        // A press here is not one of the row.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Button::new(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .icon(IconName::Ellipsis)
                .ghost()
                .xsmall()
                .tooltip(tr("Chat actions"))
                .dropdown_menu(move |popup, _, _| menu(popup)),
        )
}

/// What the menu of a chat's row offers, from its dots and from a right click.
fn chat_menu(
    workbench: &WeakEntity<Workbench>,
    folder: &str,
    origin: Origin,
    tab: Option<PathBuf>,
    gone: Option<&ChatGone>,
    menu: PopupMenu,
) -> PopupMenu {
    let of = folder.to_owned();
    let open = entry(workbench, "Open", move |this, window, cx| {
        this.open_tree_chat(&of, origin, tab.as_deref(), window, cx);
    });
    let menu = menu.item(open.icon(IconName::ArrowUpRight));
    let Some(gone) = gone.cloned() else {
        return menu;
    };
    let delete = entry(workbench, "Delete chat", move |this, window, cx| {
        this.ask_tree_chat_deletion(&gone, window, cx);
    });
    menu.separator().item(delete.icon(IconName::Trash))
}

/// A workspace that a chat of a bot has a worker in.
pub struct Work {
    /// The terminal that started the worker, when known.
    pub creator: Option<u64>,
    pub directory: PathBuf,
    pub status: Option<Status>,
}

impl ChatRow {
    /// Every workspace listed under this chat, nested ones too.
    fn lines(&self) -> impl Iterator<Item = &WorkerRow> {
        self.workers.iter().flat_map(WorkerRow::all)
    }

    fn goes(&self) -> bool {
        matches!(self.status, Some(Status::Working | Status::Waiting))
            || self.lines().any(|line| live(line.status))
    }

    fn settled_long_ago(&self, now: i64) -> bool {
        self.origin != Origin::Home && !self.goes() && self.at.is_some_and(|at| now - at > DAY)
    }
}

const fn live(status: Option<Status>) -> bool {
    matches!(status, Some(Status::Working | Status::Waiting))
}

/// Put each workspace under the chat that started its worker, else under the Home Chat, which is the first. A
/// workspace is listed once, those that run first.
fn place(chats: &mut [(ChatRow, Vec<u64>)], works: Vec<Work>, name: impl Fn(&Path) -> String) {
    for work in works {
        let listed = chats
            .iter_mut()
            .flat_map(|(chat, _)| chat.workers.iter_mut())
            .find(|worker| worker.directory == work.directory);
        if let Some(worker) = listed {
            if live(work.status) || worker.status.is_none() {
                worker.status = work.status;
            }
            continue;
        }
        let creator = work.creator;
        let at = chats
            .iter()
            .position(|(_, sessions)| creator.is_some_and(|c| sessions.contains(&c)));
        if let Some((chat, _)) = chats.get_mut(at.unwrap_or(0)) {
            chat.workers.push(WorkerRow {
                name: name(&work.directory),
                directory: work.directory,
                status: work.status,
                own: true,
                under: Vec::new(),
            });
        }
    }
    for (chat, _) in chats {
        chat.workers.sort_by_key(|worker| !live(worker.status));
    }
}

/// Take out of `works` those nested under another of them, which are listed there; their directories.
fn lift(works: &mut Vec<Work>, parents: &BTreeMap<PathBuf, PathBuf>) -> BTreeSet<PathBuf> {
    let held: BTreeSet<PathBuf> = works.iter().map(|work| work.directory.clone()).collect();
    let nested = |directory: &Path| {
        let mut above = std::iter::successors(parents.get(directory), |at| parents.get(*at));
        above.any(|at| held.contains(at))
    };
    let lifted = held.iter().filter(|d| nested(d)).cloned().collect();
    works.retain(|work| !nested(&work.directory));
    lifted
}

/// Put under each line the workspaces that are nested under its own, those that wait for the owner first.
/// `parents` has no loop.
fn nest(
    line: &mut WorkerRow,
    parents: &BTreeMap<PathBuf, PathBuf>,
    row: &impl Fn(&Path) -> (String, Option<Status>, bool),
) {
    let children = parents.iter().filter(|(_, at)| **at == line.directory);
    line.under = children
        .map(|(directory, _)| {
            let (name, status, own) = row(directory);
            let mut under = WorkerRow {
                directory: directory.clone(),
                name,
                status,
                own,
                under: Vec::new(),
            };
            nest(&mut under, parents, row);
            under
        })
        .collect();
    line.under
        .sort_by_key(|under| under.status != Some(Status::Waiting));
}

/// How many of the lines of `workers`, nested ones too, are at `status`.
fn held(workers: &[&WorkerRow], status: Status) -> usize {
    let lines = workers.iter().flat_map(|worker| worker.all());
    lines.filter(|line| line.status == Some(status)).count()
}

/// How many of the workers of an open chat are listed after `steps` of "Show more".
fn shown_workers(workers: &[&WorkerRow], steps: usize) -> usize {
    let running = workers.iter().filter(|w| live(w.status)).count();
    let first = running.min(RUNNING_SHOWN) + FINISHED_SHOWN;
    workers.len().min(first + steps * STEP)
}

impl Workbench {
    /// Read the chats and workers of every bot again.
    pub(super) fn read_bot_trees(&mut self) -> bool {
        let daemon = match &self.backend {
            Backend::Daemon(client) => Some(client.since.clone()),
            Backend::Local(_) => None,
        };
        let store = self.bots.automations.as_ref();
        let works = store.zip(daemon.as_deref());
        let works = works.map_or_default(|(store, daemon)| crate::cli::bot_workers(store, daemon));
        let history = store.and_then(|store| store.history().ok());
        // The automation that each of the terminals of this daemon was opened for.
        let runs: Vec<(u64, String)> = history
            .into_iter()
            .flat_map(|history| history.runs)
            .flat_map(|(name, runs)| {
                let daemon = daemon.clone();
                runs.into_iter().filter_map(move |run| match run.outcome {
                    Outcome::Started(session) if run.daemon == daemon => {
                        Some((session, name.clone()))
                    }
                    _ => None,
                })
            })
            .collect();
        let handed = self
            .bots
            .shown()
            .and_then(|store| store.handed().read().ok());
        let handed = handed.unwrap_or_default();
        let released = self
            .bots
            .shown()
            .and_then(|store| store.handed().released().ok())
            .unwrap_or_default();
        let trees = self
            .bots
            .list
            .iter()
            .map(|bot| {
                let of_bot = works.iter().filter(|(folder, work)| {
                    *folder == bot.folder && !released.contains(&work.directory)
                });
                let mut of_bot: Vec<Work> = of_bot
                    .map(|(_, work)| Work {
                        creator: work.creator,
                        directory: work.directory.clone(),
                        status: work.status,
                    })
                    .collect();
                let held = handed.iter().filter(|(_, folder)| **folder == bot.folder);
                of_bot.extend(held.map(|(path, _)| Work {
                    creator: None,
                    directory: path.clone(),
                    status: None,
                }));
                (bot.folder.clone(), self.tree_of(bot, of_bot, &runs))
            })
            .collect();
        let changed = trees != self.bots.trees;
        self.bots.trees = trees;
        changed
    }

    /// The bot under which the workspace of `path` is listed.
    pub(super) fn bot_over(&self, path: &Path) -> Option<&Bot> {
        let folder = self.bots.trees.iter().find_map(|(folder, chats)| {
            let mut lines = chats.iter().flat_map(ChatRow::lines);
            lines
                .any(|line| line.own && line.directory == path)
                .then_some(folder)
        })?;
        self.bots.list.iter().find(|bot| &bot.folder == folder)
    }

    /// "Move to Project": the workspace of `path` is its project's again, and no bot's.
    pub(super) fn move_to_project(&mut self, path: &Path, cx: &mut Context<Self>) {
        let released = self.bots.shown().map(|store| store.handed().release(path));
        if let Some(Err(error)) = released {
            self.sidebar.report(error);
        }
        self.read_bot_trees();
        cx.notify();
    }

    /// Whether the list of bots has the workspace of `path` under one of them.
    pub(super) fn under_a_bot(&self, path: &Path) -> bool {
        let mut chats = self.bots.trees.values().flatten();
        chats.any(|chat| chat.lines().any(|line| line.own && line.directory == path))
    }

    fn tree_of(&self, bot: &Bot, mut works: Vec<Work>, runs: &[(u64, String)]) -> Vec<ChatRow> {
        let home = HomeChat::read(&bot.home);
        let notes = ChatNotes::read(&bot.home).unwrap_or_default();
        let mut chats = vec![(
            ChatRow {
                origin: Origin::Home,
                name: tr("Home Chat").to_owned(),
                tab: None,
                status: None,
                session: None,
                unread: false,
                at: None,
                workers: Vec::new(),
            },
            Vec::new(),
        )];
        let tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(&bot.home))
            .flat_map(|w| &w.tabs)
            .filter(|tab| tab.agent.is_some());
        for tab in tabs {
            let Some(file) = tab.status_file.clone() else {
                continue;
            };
            let sessions = tab.layout.panes();
            let sessions: Vec<u64> = sessions
                .iter()
                .filter_map(|pane| self.panes.get(pane)?.session)
                .collect();
            let conversation = fs::read_to_string(session_file(&file)).ok();
            let conversation = conversation.as_deref().map(str::trim);
            let is_home = home.as_ref().is_some_and(|home| {
                home.tab.as_ref() == Some(&file)
                    || home
                        .session
                        .as_deref()
                        .is_some_and(|s| Some(s) == conversation)
            });
            let at = fs::metadata(&file)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .and_then(|at| i64::try_from(at.as_secs()).ok());
            if is_home && chats[0].0.tab.is_none() {
                let (chat, of) = &mut chats[0];
                (chat.tab, chat.status, chat.at, *of) = (Some(file), tab.status, at, sessions);
                chat.session = conversation.map(str::to_owned);
                chat.unread = tab.unread;
                continue;
            }
            let run = runs.iter().find(|(s, _)| sessions.contains(s));
            let named = conversation
                .and_then(|id| notes.name(id))
                .map(str::to_owned);
            let name = named
                // What its tab was given to be called.
                .or_else(|| tab.custom_title.clone())
                .or_else(|| run.map(|(_, name)| name.clone()))
                .or_else(|| tab.name.clone())
                .unwrap_or_else(|| tr("New chat").to_owned());
            let origin = if run.is_some() {
                Origin::Automation
            } else {
                Origin::Side
            };
            let row = ChatRow {
                origin,
                name,
                tab: Some(file),
                status: tab.status,
                session: conversation.map(str::to_owned),
                unread: tab.unread,
                at,
                workers: Vec::new(),
            };
            chats.push((row, sessions));
        }
        works.retain(|work| work.directory != bot.home);
        self.place_works(&mut chats, works);
        chats.into_iter().map(|(chat, _)| chat).collect()
    }

    /// Put the workspaces of the workers under their chats, with what is nested under each.
    fn place_works(&self, chats: &mut [(ChatRow, Vec<u64>)], mut works: Vec<Work>) {
        // What has a terminal is not asleep, whether or not its worker still works.
        for work in &mut works {
            work.status = self.line_status(&work.directory, work.status);
        }
        let parents = self.parents();
        let said: BTreeMap<PathBuf, Option<Status>> = works
            .iter()
            .map(|work| (work.directory.clone(), work.status))
            .collect();
        let lifted = lift(&mut works, &parents);
        place(chats, works, |path| self.labels_of(path).1);
        let row = |path: &Path| {
            let status = said.get(path).copied().flatten();
            let status = self.line_status(path, status.filter(|s| live(Some(*s))));
            (self.labels_of(path).1, status, lifted.contains(path))
        };
        for (chat, _) in chats {
            for worker in &mut chat.workers {
                nest(worker, &parents, &row);
            }
        }
    }

    /// What the line of the workspace at `path` shows, `said` being what is told of its worker.
    fn line_status(&self, path: &Path, said: Option<Status>) -> Option<Status> {
        if live(said) {
            return said;
        }
        let tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_deref() == Some(path))
            .flat_map(|w| &w.tabs);
        let shown = tabs.clone().filter_map(|tab| tab.status);
        let waiting = shown.clone().find(|s| *s == Status::Waiting);
        let live = waiting.or_else(|| shown.clone().find(|s| *s == Status::Working));
        live.or_else(|| tabs.clone().next().map(|_| Status::Done))
    }

    /// What folds the list under a bot, with how many workspaces are in it.
    pub(super) fn tree_fold(
        &self,
        bot: &Bot,
        group: &SharedString,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        // Nothing to fold, no arrow.
        if self.bots.trees.get(&bot.folder).is_none_or(Vec::is_empty) {
            return None;
        }
        let folded = self.bots.layout.folded_bots.contains(&bot.folder);
        let said = if folded {
            trf("Unfold {}", &[&bot.name])
        } else {
            trf("Fold {}", &[&bot.name])
        };
        let of = bot.folder.clone();
        let selector = format!("fold-{of}");
        Some(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .absolute()
                .right_0()
                .flex()
                .items_center()
                .text_color(cx.theme().muted_foreground)
                .opacity(0.)
                .group_hover(group.clone(), |fold| fold.opacity(1.))
                .child(
                    Icon::new(if folded {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size_3p5(),
                )
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(said.clone()).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.fold_bot(&of, cx);
                })),
        )
    }

    /// The rows under the row of the bot.
    pub(super) fn bot_tree(&self, folder: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(chats) = self.bots.trees.get(folder) else {
            return Vec::new();
        };
        if self.bots.layout.folded_bots.contains(folder) {
            return Vec::new();
        }
        let now = now().cast_signed();
        let older = chats.iter().filter(|c| c.settled_long_ago(now)).count();
        let older = if older >= OLDER_MIN { older } else { 0 };
        let is_older = |chat: &&ChatRow| older > 0 && chat.settled_long_ago(now);
        let mut rows = Vec::new();
        for (at, chat) in chats.iter().enumerate().filter(|(_, c)| !is_older(c)) {
            self.tree_chat_rows(folder, at, chat, &mut rows, cx);
        }
        if older == 0 {
            return rows;
        }
        let open = self.bots.older_shown.contains(folder);
        let said = if open {
            tr("Hide older").to_owned()
        } else {
            trf("Show {} older", &[&older.to_string()])
        };
        let of = folder.to_owned();
        rows.push(
            more_row(format!("older-{folder}"), said, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.bots.older_shown.remove(&of) {
                        this.bots.older_shown.insert(of.clone());
                    }
                    cx.notify();
                }))
                .into_any_element(),
        );
        if open {
            for (at, chat) in chats.iter().enumerate().filter(|(_, c)| is_older(c)) {
                self.tree_chat_rows(folder, at, chat, &mut rows, cx);
            }
        }
        rows
    }

    /// The row of a chat, and those of its workers when it is unfolded.
    fn tree_chat_rows(
        &self,
        folder: &str,
        at: usize,
        chat: &ChatRow,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        let hidden = self.bots.layout.hide_sleeping_workers;
        let workers: Vec<&WorkerRow> = chat
            .workers
            .iter()
            .filter(|w| !hidden || w.all().iter().any(|line| line.status.is_some()))
            .collect();
        let key = format!(
            "{folder}/{}",
            chat.tab.as_deref().map_or_default(Path::to_string_lossy)
        );
        let open = self.bots.open_chats.contains(&key);
        let fold = (!workers.is_empty()).then(|| {
            Self::fold_workers(
                &key,
                format!("fold-{folder}-{at}"),
                &chat.name,
                workers.len(),
                open,
                cx,
            )
        });
        rows.push(self.chat_line(folder, at, chat, &workers, open, fold, cx));
        if open {
            self.worker_rows(&key, &format!("{folder}-{at}"), &workers, rows, cx);
        }
    }

    /// The row of a chat: what it is and does, what waits for the owner in it, else when it last did something, and
    /// its menu.
    #[allow(clippy::too_many_arguments)]
    fn chat_line(
        &self,
        folder: &str,
        at: usize,
        chat: &ChatRow,
        workers: &[&WorkerRow],
        open: bool,
        fold: Option<Stateful<Div>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (icon, kind) = match chat.origin {
            Origin::Home => (IconName::House, tr("Home Chat")),
            Origin::Automation => (IconName::CalendarClock, tr("Automation run")),
            Origin::Side => (IconName::MessageSquare, tr("Side chat")),
        };
        let live = chat
            .status
            .filter(|s| matches!(s, Status::Working | Status::Waiting | Status::Failed));
        let glyph = div()
            .id("kind")
            .relative()
            .flex_none()
            .child(Icon::new(icon).xsmall().text_color(muted))
            .children(status_dot(live, cx).map(|dot| {
                let selector = format!("live-{folder}-{at}");
                dot.debug_selector(move || selector)
                    .absolute()
                    .right(px(-3.))
                    .bottom(px(-2.))
            }))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(kind).build(window, cx)
            });
        // Unfolded, a worker's own line says that it waits.
        let counted = |status| if open { 0 } else { held(workers, status) };
        let asks = usize::from(chat.status == Some(Status::Waiting)) + counted(Status::Waiting);
        let running = counted(Status::Working);
        let beside = if running > 0 {
            Some(trf("{} running", &[&running.to_string()]))
        } else if asks > 0 {
            None
        } else {
            let since = chat.at.map(|at| now().cast_signed() - at);
            since.map(|since| age(u64::try_from(since).unwrap_or_default()))
        };
        let badge = (asks > 0).then(|| {
            let selector = format!("asks-{folder}-{at}-{asks}");
            div()
                .debug_selector(move || selector)
                .flex_none()
                .px_1()
                .rounded_md()
                .bg(theme.warning.opacity(0.15))
                .text_color(theme.warning)
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(asks.to_string())
        });
        let shown = chat.tab.as_deref().is_some_and(|file| {
            let tab = self.tab().and_then(|tab| tab.status_file.as_deref());
            tab == Some(file)
        });
        let (of, tab, origin) = (folder.to_owned(), chat.tab.clone(), chat.origin);
        // The Home Chat that is listed is the living one, which stays.
        let gone = (chat.origin != Origin::Home && chat.tab.is_some()).then(|| ChatGone {
            folder: folder.to_owned(),
            name: chat.name.clone(),
            tab: tab.clone(),
            session: chat.session.clone(),
        });
        let selector = format!("tree-{folder}-{at}");
        let group = SharedString::from(selector.clone());
        let workbench = cx.weak_entity();
        let menu = {
            let (of, tab) = (of.clone(), tab.clone());
            move |menu: PopupMenu| {
                chat_menu(&workbench, &of, origin, tab.clone(), gone.as_ref(), menu)
            }
        };
        let dots = chat_dots(
            format!("chat-menu-{folder}-{at}"),
            group.clone(),
            menu.clone(),
        );
        tree_row(selector, px(20.), cx)
            .group(group)
            .when(shown, |row| row.bg(cx.theme().sidebar_accent))
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(chat.unread || shown, |name| {
                        name.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(chat.name.clone()),
            )
            .children(beside.map(|beside| div().flex_none().text_color(muted).child(beside)))
            .children(badge)
            .child(dots)
            .children(fold)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_tree_chat(&of, origin, tab.as_deref(), window, cx);
            }))
            .context_menu(move |popup, _, _| menu(popup))
            .into_any_element()
    }

    /// Ask before a chat of the list of bots is deleted.
    fn ask_tree_chat_deletion(
        &mut self,
        gone: &ChatGone,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = gone.session.as_deref();
        if session.is_some_and(|id| self.kept_for_a_room(id, cx)) {
            return;
        }
        if !self.prefs.confirmations.chats {
            self.delete_tree_chat(gone, window, cx);
            return;
        }
        let Some(bot) = self.bots.list.iter().find(|bot| bot.folder == gone.folder) else {
            return;
        };
        let mut lines = vec![
            Line::Heading(gone.name.clone()),
            Line::Text(trf(DELETED, &[&bot.name])),
        ];
        let panes = self.panes_of_status(gone.tab.as_deref());
        lines.extend(listed(
            "Running programs that will be stopped: {}",
            &self.running_in(&panes, cx),
        ));
        let gone = gone.clone();
        let delete = Choice::new("delete-chat", "Delete", true, move |this, window, cx| {
            this.delete_tree_chat(&gone, window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Delete this chat?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx)
            .skippable("confirmations.chats");
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The panes of the tab whose agent reports in `file`.
    fn panes_of_status(&self, file: Option<&Path>) -> Vec<Id> {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.find(|tab| file.is_some() && tab.status_file.as_deref() == file);
        tab.map_or_default(|tab| tab.layout.panes())
    }

    fn delete_tree_chat(&mut self, gone: &ChatGone, window: &mut Window, cx: &mut Context<Self>) {
        let bot = self.bots.list.iter().find(|bot| bot.folder == gone.folder);
        let Some(bot) = bot.cloned() else {
            return;
        };
        let home = &bot.home;
        self.hand_over_runs(
            &bot,
            gone.session.as_deref(),
            gone.tab.as_deref(),
            Why::Deleted,
        );
        let kept = gone
            .session
            .as_deref()
            .map(|id| ChatNotes::delete(home, id));
        if let Some(Err(error)) = kept {
            self.sidebar.report(format!("chats.toml: {error}"));
            return;
        }
        let panes = self.panes_of_status(gone.tab.as_deref());
        self.close_panes(&panes, window, cx);
        self.read_bot_page(cx);
        self.follow_bot_rows(cx);
        cx.notify();
    }

    /// The workspaces of a chat that is unfolded, as many as "Show more" asked for.
    fn worker_rows(
        &self,
        key: &str,
        of: &str,
        workers: &[&WorkerRow],
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        let steps = self.bots.steps.get(key).copied().unwrap_or_default();
        let shown = shown_workers(workers, steps);
        // The one that is shown stays listed.
        let open = self.workspace().path.as_ref();
        for (index, worker) in workers.iter().enumerate() {
            let holds = worker.all().iter().any(|l| open == Some(&l.directory));
            if index < shown || holds {
                self.worker_branch(&format!("worker-{of}-{index}"), worker, 0, rows, cx);
            }
        }
        let rest = (workers.len() - shown).min(STEP);
        let key = key.to_owned();
        if rest > 0 {
            let said = if rest == 1 {
                trf("Show {} more worker", &["1"])
            } else {
                trf("Show {} more workers", &[&rest.to_string()])
            };
            let key = key.clone();
            rows.push(
                more_row(format!("more-{of}"), said, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        *this.bots.steps.entry(key.clone()).or_default() += 1;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if steps > 0 {
            rows.push(
                more_row(format!("fewer-{of}"), tr("Show fewer").to_owned(), cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.bots.steps.remove(&key);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
    }

    /// The line of a workspace and, unless folded as in the list of workspaces, those nested under it.
    fn worker_branch(
        &self,
        selector: &str,
        worker: &WorkerRow,
        depth: u8,
        rows: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        let key = lineage_key(&worker.directory);
        let folded = self.kept.view.list.folded.contains(&key);
        let fold = (!worker.under.is_empty()).then(|| {
            let count = worker.under.len();
            let selector = format!("fold-{selector}");
            Self::fold_line(selector, &worker.name, count, !folded, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_fold(key.clone(), cx);
                },
            ))
        });
        rows.push(self.worker_line(selector, worker, depth, fold, cx));
        if !folded {
            for (index, under) in worker.under.iter().enumerate() {
                let selector = format!("{selector}-{index}");
                self.worker_branch(&selector, under, depth.saturating_add(1), rows, cx);
            }
        }
    }

    /// The line of one workspace, with what "Worker display" asks of it, as a compact card of Orca: its state takes the
    /// place of its time, and its menu is that of the workspace.
    fn worker_line(
        &self,
        selector: &str,
        worker: &WorkerRow,
        depth: u8,
        fold: Option<Stateful<Div>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let layout = &self.bots.layout;
        let muted = cx.theme().muted_foreground;
        let directory = worker.directory.clone();
        let project = self
            .sidebar
            .projects
            .iter()
            .enumerate()
            .find(|(_, project)| project.worktrees.iter().any(|w| w.path == directory));
        let tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(&directory))
            .flat_map(|w| &w.tabs);
        let unread = tabs.clone().any(|tab| tab.unread);
        // The agent behind the state of the line: the one that needs the owner, failed or works.
        let agent = tabs
            .filter_map(|tab| Some((urgency(tab.status), tab.agent.clone()?)))
            .min_by_key(|(urgency, _)| std::cmp::Reverse(*urgency))
            .map(|(_, agent)| agent)
            .filter(|_| layout.shows(WorkerPart::AgentIcon));
        let state = worker
            .status
            .filter(|status| !matches!(status, Status::Done | Status::Running))
            .filter(|_| layout.shows(WorkerPart::Status));
        let age = self
            .age_of(&directory)
            .filter(|_| state.is_none() && layout.shows(WorkerPart::Timestamp));
        let badge = project
            .filter(|_| layout.shows(WorkerPart::ProjectBadge))
            .map(|(number, project)| project_badge(number, &project.repository));
        let name = project
            .filter(|_| layout.shows(WorkerPart::ProjectName))
            .map(|(_, project)| project.repository.name.clone());
        let shown = self.workspace().path.as_ref() == Some(&directory);
        let quiet = state.is_none() && !unread && !shown;
        // The name of the project starts under that of the workspace.
        let inset = badge.iter().count() + agent.iter().count();
        let inset = px(f32::from(u8::try_from(inset).unwrap_or_default()).mul_add(22., 36.));
        let indent = px(f32::from(depth) * 12.);
        let line = tree_row(selector.to_owned(), px(36.) + indent, cx)
            .when(shown, |row| row.bg(cx.theme().sidebar_accent))
            .children(badge)
            .children(agent.map(|agent| agent_mark(selector, &agent)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(quiet, |name| name.text_color(muted))
                    .when(unread, |name| name.font_weight(FontWeight::SEMIBOLD))
                    .child(worker.name.clone()),
            )
            .children(state.map(|state| {
                let selector = format!("state-{selector}");
                div()
                    .debug_selector(move || selector)
                    .flex_none()
                    .size_3p5()
                    .child(crate::look::status_mark(state, cx))
            }))
            .children(age.map(|age| div().flex_none().text_color(muted).child(age)))
            .children(fold)
            .on_click(cx.listener({
                let directory = directory.clone();
                move |this, _, window, cx| {
                    this.show_workspace(Some(directory.clone()), window, cx);
                }
            }));
        let workbench = cx.weak_entity();
        div()
            .id(SharedString::from(format!("card-{selector}")))
            .flex()
            .flex_col()
            .child(line)
            .children(name.map(|name| {
                div()
                    .mx_2()
                    .pl(inset + indent)
                    .truncate()
                    .text_size(px(10.))
                    .text_color(muted)
                    .child(name)
            }))
            .context_menu(move |menu, window, cx| {
                Self::workspace_menu(&workbench, &directory, true, menu, window, cx)
            })
            .into_any_element()
    }

    /// Read the rows of the bots again, and follow the workspace that is shown among them.
    pub(super) fn follow_bot_rows(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.read_bot_rows();
        self.follow_active_lines(cx);
        changed
    }

    /// Unfold a folded bot when the workspace that is shown becomes one of its workers, which only it lists while bot
    /// workspaces are hidden from the list of workspaces. A fold that the owner chose stays until then.
    pub(super) fn follow_active_lines(&mut self, cx: &mut Context<Self>) {
        let shown = self.workspace().path.clone();
        let only_here = !self.kept.view.list.filters.list_bot_workspaces;
        let mut unfold = Vec::new();
        for (folder, chats) in &self.bots.trees {
            let mut workers = chats.iter().flat_map(ChatRow::lines);
            let active = workers
                .find(|worker| Some(&worker.directory) == shown.as_ref())
                .map(|worker| worker.directory.clone());
            let seen = (only_here, active);
            if self.bots.active_lines.get(folder) == Some(&seen) {
                continue;
            }
            if only_here && seen.1.is_some() && self.bots.layout.folded_bots.contains(folder) {
                unfold.push(folder.clone());
            }
            self.bots.active_lines.insert(folder.clone(), seen);
        }
        for folder in unfold {
            self.fold_bot(&folder, cx);
        }
    }

    /// The count and the arrow that fold the workers of a chat.
    fn fold_workers(
        key: &str,
        selector: String,
        name: &str,
        count: usize,
        open: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key = key.to_owned();
        Self::fold_line(selector, name, count, open, cx).on_click(cx.listener(
            move |this, _, _, cx| {
                cx.stop_propagation();
                if !this.bots.open_chats.remove(&key) {
                    this.bots.open_chats.insert(key.clone());
                }
                cx.notify();
            },
        ))
    }

    /// The count and the arrow of what folds the lines under `name`.
    fn fold_line(
        selector: String,
        name: &str,
        count: usize,
        open: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let said = if open {
            trf("Fold {}", &[name])
        } else {
            trf("Unfold {}", &[name])
        };
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .when(!open, |fold| fold.child(count.to_string()))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall(),
            )
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(said.clone()).build(window, cx)
            })
    }

    fn open_tree_chat(
        &mut self,
        folder: &str,
        origin: Origin,
        tab: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if origin == Origin::Home {
            self.open_bot(folder, window, cx);
            return;
        }
        let Some(home) = self.bots.list.iter().find(|b| b.folder == folder) else {
            return;
        };
        self.enter_workspace(Some(home.home.clone()));
        let at = self
            .workspace()
            .tabs
            .iter()
            .position(|t| t.status_file.as_deref() == tab);
        if let Some(at) = at {
            self.show_tab(at, window, cx);
        }
        self.focus_active(window, cx);
    }

    /// Fold or unfold the list under one bot, or under all of them.
    pub(super) fn fold_bot(&mut self, folder: &str, cx: &mut Context<Self>) {
        let folder = folder.to_owned();
        self.change_folders(
            move |layout| {
                if !layout.folded_bots.remove(&folder) {
                    layout.folded_bots.insert(folder);
                }
            },
            cx,
        );
    }

    pub(super) fn fold_all_bots(&mut self, folded: bool, cx: &mut Context<Self>) {
        let bots: Vec<String> = self.bots.list.iter().map(|b| b.folder.clone()).collect();
        self.change_folders(
            move |layout| {
                layout.folded_bots.clear();
                if folded {
                    layout.folded_bots.extend(bots);
                }
            },
            cx,
        );
    }
}

fn tree_row(selector: String, inset: Pixels, cx: &Context<Workbench>) -> Stateful<Div> {
    let hover = cx.theme().sidebar_accent;
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_1p5()
        .mx_2()
        .pl(inset)
        .pr_2()
        .py_0p5()
        .rounded_md()
        .text_xs()
        .cursor_pointer()
        .hover(move |row| row.bg(hover))
}

/// How much a tab asks to be looked at.
const fn urgency(status: Option<Status>) -> u8 {
    match status {
        Some(Status::Waiting) => 3,
        Some(Status::Failed) => 2,
        Some(Status::Working) => 1,
        _ => 0,
    }
}

/// The mark of an agent: the first letter of its name, which Orca shows for an agent without a logo of its own.
pub(super) fn agent_mark(line: &str, agent: &str) -> Stateful<Div> {
    let kind = agent.split(':').next().unwrap_or(agent);
    let named = AGENTS.iter().find(|one| one.id == kind);
    let name = SharedString::from(named.map_or(kind, |one| one.name).to_owned());
    let letter = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let selector = format!("agent-{kind}-{line}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex_none()
        .child(badge_of(kind, letter))
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(name.clone()).build(window, cx)
        })
}

fn more_row(selector: String, said: String, cx: &Context<Workbench>) -> Stateful<Div> {
    tree_row(selector, px(36.), cx)
        .text_color(cx.theme().muted_foreground)
        .child(said)
}

fn status_dot(status: Option<Status>, cx: &Context<Workbench>) -> Option<Div> {
    let color = match status? {
        Status::Working => cx.theme().primary,
        Status::Waiting => cx.theme().warning,
        Status::Failed => cx.theme().danger,
        Status::Done | Status::Running => return None,
    };
    Some(div().size_1p5().rounded_full().bg(color))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{ChatRow, Origin, Work, lift, nest, place, shown_workers};
    use crate::status::Status;

    fn chat(origin: Origin, sessions: &[u64]) -> (ChatRow, Vec<u64>) {
        let row = ChatRow {
            origin,
            name: String::new(),
            tab: None,
            status: None,
            session: None,
            unread: false,
            at: Some(0),
            workers: Vec::new(),
        };
        (row, sessions.to_vec())
    }

    fn work(creator: Option<u64>, directory: &str, status: Option<Status>) -> Work {
        Work {
            creator,
            directory: directory.into(),
            status,
        }
    }

    #[test]
    fn a_worker_is_listed_once_under_the_chat_that_started_it_else_under_the_home_chat() {
        let mut chats = vec![chat(Origin::Home, &[1]), chat(Origin::Side, &[2])];
        let works = vec![
            work(Some(9), "/w/gone", None),
            work(Some(2), "/w/side", None),
            work(None, "/w/side", Some(Status::Working)),
            work(Some(1), "/w/mine", Some(Status::Waiting)),
        ];
        place(&mut chats, works, |path: &Path| path.display().to_string());
        let names = |at: usize| {
            let workers: &[super::WorkerRow] = &chats[at].0.workers;
            workers.iter().map(|w| w.name.as_str()).collect::<Vec<_>>()
        };
        // Those that run first.
        assert_eq!(names(0), ["/w/mine", "/w/gone"]);
        assert_eq!(names(1), ["/w/side"]);
        assert_eq!(chats[1].0.workers[0].status, Some(Status::Working));
        assert!(chats[1].0.goes() && !chats[1].0.settled_long_ago(1_000_000));
    }

    #[test]
    fn five_that_run_and_two_more_are_listed_and_each_step_adds_eight() {
        let works = (0..20).map(|n| {
            let status = (n < 9).then_some(Status::Working);
            work(None, &format!("/w/{n}"), status)
        });
        let mut chats = vec![chat(Origin::Home, &[])];
        place(&mut chats, works.collect(), |_| String::new());
        let workers: Vec<&super::WorkerRow> = chats[0].0.workers.iter().collect();
        let workers = &workers;
        assert_eq!(shown_workers(workers, 0), 7);
        assert_eq!(shown_workers(workers, 1), 15);
        assert_eq!(shown_workers(workers, 2), 20);
    }

    #[test]
    fn a_workspace_nested_under_a_worker_is_listed_under_it_and_not_twice() {
        let work = |directory: &str| Work {
            creator: None,
            directory: directory.into(),
            status: None,
        };
        let parents = [("/b", "/a"), ("/c", "/b"), ("/d", "/a")]
            .map(|(child, parent)| (child.into(), parent.into()))
            .into();
        let mut works = vec![work("/c"), work("/a")];
        let lifted = lift(&mut works, &parents);
        assert_eq!(works.len(), 1);
        assert!(lifted.contains(std::path::Path::new("/c")));
        let mut line = super::WorkerRow {
            directory: "/a".into(),
            name: "a".to_owned(),
            status: None,
            own: true,
            under: Vec::new(),
        };
        nest(&mut line, &parents, &|path| {
            let status = (path == std::path::Path::new("/d")).then_some(Status::Waiting);
            (path.display().to_string(), status, lifted.contains(path))
        });
        let lines: Vec<(&str, bool)> = line
            .all()
            .iter()
            .map(|l| (l.name.as_str(), l.own))
            .collect();
        // The one that waits comes before its sibling.
        assert_eq!(
            lines,
            [("a", true), ("/d", false), ("/b", false), ("/c", true)]
        );
    }
}
