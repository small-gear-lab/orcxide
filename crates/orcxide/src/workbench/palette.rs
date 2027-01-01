//! The list that opens over the window: to jump to a workspace or a tab, or to open a file.

use crate::browser::address::website;
use crate::i18n::{tr, trf};
use crate::plugins::{self, Action};
use orcxide_core::Template;
use std::path::{Path, PathBuf};

use crate::remotes::Remote;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Backspace, IndentInline, Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Link, Session, files, follow_links, rank, symbols};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use super::bot_templates::mascot;
use super::browser::history;
use super::jump::{Entry, Found, Part, find, find_bots};
use super::palette_actions::Do;
use super::palette_filter::{Choices, Filter, Menu};
use super::palette_tasks::pasted;
use super::past::time_ago;
use super::recent_files::recent_first;
use super::settings::Section;
use super::ssh_hosts::host_files;
use crate::browser::address::{address, typed_address};
use crate::browser::history::History;

/// How many visited pages the search of the menu of a new tab lists.
const VISITED: usize = 5;

/// How many past sessions are listed.
pub(super) const SESSIONS: usize = 200;

/// The title, the agent and the directory.
fn label(session: &Session, account: Option<&str>) -> String {
    let place = session
        .directory
        .as_ref()
        .and_then(|d| d.file_name())
        .map_or_default(|name| format!(" — {}", name.to_string_lossy()));
    let account = account.map_or_default(|name| format!(" {name}"));
    format!("{} ({}{account}){place}", session.title, session.agent)
}

// Ported from Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/shared/quick-open/quick-open-query-target.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
/// `path:line[:column]` in its parts. A compiler prints a colon after it, which gets copied too.
fn location(query: &str) -> (&str, Option<u32>, Option<u32>) {
    let number = |text: &str| {
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        digits
            .then(|| text.parse::<u32>().ok())
            .flatten()
            .filter(|&n| n > 0)
    };
    let trimmed = query.strip_suffix(':').unwrap_or(query);
    let Some((rest, last)) = trimmed.rsplit_once(':') else {
        return (query, None, None);
    };
    let Some(last) = number(last) else {
        return (query, None, None);
    };
    let (name, line, column) = match rest.rsplit_once(':') {
        Some((name, line)) if number(line).is_some() => (name, number(line), Some(last)),
        _ => (rest, Some(last), None),
    };
    // A drive letter is not a name.
    if name.is_empty() || name.ends_with(':') || (name.len() == 1 && name != ".") {
        return (query, None, None);
    }
    (name, line, column)
}

/// How many rows are shown at once.
const ROWS: usize = 14;

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(palette, [PaletteUp, PaletteDown, PaletteFirst, PaletteLast]);
}
use keys::{PaletteDown, PaletteFirst, PaletteLast, PaletteUp};

/// The keys that move in the list, as those of the list of Orca: the field gives up its own on these.
pub(super) fn bind_keys(cx: &mut App) {
    const IN: Option<&str> = Some("Palette > Input");
    cx.bind_keys([
        KeyBinding::new("ctrl-n", PaletteDown, IN),
        KeyBinding::new("ctrl-j", PaletteDown, IN),
        KeyBinding::new("ctrl-p", PaletteUp, IN),
        KeyBinding::new("ctrl-k", PaletteUp, IN),
        KeyBinding::new("home", PaletteFirst, IN),
        KeyBinding::new("end", PaletteLast, IN),
    ]);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    /// An address for the browser view.
    Page(String),
    /// A file of a workspace of a host.
    HostFile {
        place: (String, PathBuf),
        file: String,
    },
    Workspace(PathBuf),
    Tab {
        workspace: usize,
        tab: usize,
    },
    File(PathBuf),
    Symbol {
        path: PathBuf,
        line: u32,
        column: u32,
    },
    Agent(Box<crate::launch::Launch>),
    Session {
        session: Box<Session>,
        account: Option<String>,
    },
    NewWorktree {
        repository: PathBuf,
        name: String,
    },
    PluginCommand(Action),
    PluginPanel(Action),
    Host {
        remote: Remote,
        path: PathBuf,
    },
    Bot(String),
    /// A group chat of bots.
    Group(u64),
    /// From the bots alone back to everything, searched for this.
    SearchAll(String),
    Settings(Section),
    NewTab,
    NewPage,
    /// The dialog of a new bot with the list of templates open.
    Templates,
    /// The list of templates with this one picked.
    Template(&'static str),
    /// A page that was typed.
    GoTo(String),
    Do(Do),
    /// An issue or a review that a workspace is made for.
    Task(Link),
    AskWorktree(PathBuf),
    /// The workspace that the one asked about is nested under.
    Parent(PathBuf),
    /// Where a new thread is started; Home without a path.
    ThreadPlace(Option<PathBuf>),
    /// The workspace that the tab asked about moves to.
    MoveTab(PathBuf),
    /// A page of the browser goes to a workspace of an SSH host, as the browser keeps it.
    MovePage(String),
    Remove {
        repository: PathBuf,
        path: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Jump,
    Files,
    Agents,
    Sessions,
    /// The search of the menu of the button for a new tab.
    Create,
    /// The parent of a workspace.
    Parent,
    /// The workspaces a new thread can be started in.
    ThreadPlace,
    /// The workspaces a tab can move to.
    MoveTab,
}

pub(super) struct Palette {
    pub(super) kind: Kind,
    pub(super) input: Entity<InputState>,
    /// What can be chosen, with the words that are searched.
    targets: Vec<Target>,
    labels: Vec<String>,
    /// Only bots and group chats are listed, after an `@` as in Orca.
    bots: bool,
    /// The visited pages, for the search of the menu of the button for a new tab.
    visited: History,
    /// What the list to jump with searches, in place of the two above.
    entries: Vec<Entry>,
    /// What fits the query, best first.
    shown: Vec<Found>,
    selected: usize,
    /// The line and column that were asked for with the name of a file.
    at: (Option<u32>, Option<u32>),
    /// The search for symbols, and what is said instead of them.
    symbols: Option<Task<()>>,
    note: Option<SharedString>,
    /// The search for issues and pull requests.
    pub(super) searching: Option<Task<()>>,
    /// What the list to jump with can be narrowed to, and what it is narrowed to.
    pub(super) choices: Choices,
    pub(super) filter: Filter,
    pub(super) menu: Option<Menu>,
    _events: Subscription,
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn palette_selection(&self) -> Option<usize> {
        self.palette.as_ref().map(|palette| palette.selected)
    }

    #[cfg(test)]
    pub(super) fn palette_titles(&self) -> Vec<String> {
        let shown = self.palette.iter().flat_map(|palette| &palette.shown);
        shown.map(|found| found.title.clone()).collect()
    }

    pub(super) fn open_palette(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.as_ref().is_some_and(|p| p.kind == kind) {
            self.close_palette(window, cx);
            return;
        }
        let placeholder: SharedString = match kind {
            Kind::Jump => tr("Jump to...").into(),
            Kind::Files => tr("Open a file").into(),
            Kind::Agents => tr("Start an agent").into(),
            Kind::Sessions => tr("Resume a session").into(),
            Kind::Create => tr("Search open tabs, history, files, URLs, agents…").into(),
            Kind::Parent => {
                let child = self.sidebar.parenting.as_deref();
                let name = child.map_or_default(|path| self.workspace_name(path));
                trf("Set parent for {}", &[&name]).into()
            }
            Kind::ThreadPlace => tr("Search workspaces…").into(),
            Kind::MoveTab => tr("Move Tab to Workspace").into(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                this.narrow_to_bots(window, cx);
                this.filter(cx);
            }
            InputEvent::PressEnter { secondary, .. } => this.choose(*secondary, window, cx),
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let listed: Vec<(String, Target)> = match kind {
            Kind::Jump | Kind::Files | Kind::Sessions => Vec::new(),
            Kind::Agents => self
                .launches()
                .into_iter()
                .chain(self.chores())
                .map(|launch| (launch.name.clone(), Target::Agent(Box::new(launch))))
                .collect(),
            Kind::Create => self.open_tabs_and_agents(cx),
            Kind::Parent => {
                let child = self.sidebar.parenting.clone();
                child.map_or_default(|child| self.parent_choices(&child))
            }
            Kind::ThreadPlace => self
                .thread_places()
                .into_iter()
                .map(|(title, path)| (title, Target::ThreadPlace(path)))
                .collect(),
            Kind::MoveTab => {
                let tab = self.sidebar.tab_moves.asked;
                if self.sidebar.tab_moves.asked_page.is_some() {
                    self.page_move_targets(cx)
                } else {
                    tab.map_or_default(|tab| self.tab_move_targets(tab, cx))
                }
            }
        };
        let (labels, targets) = listed.into_iter().unzip();
        let entries = if kind == Kind::Jump {
            self.read_history();
            self.read_purposes();
            self.jump_entries(cx)
        } else {
            Vec::new()
        };
        self.palette = Some(Palette {
            kind,
            input,
            targets,
            labels,
            bots: false,
            visited: if kind == Kind::Create {
                history::kept()
            } else {
                History::default()
            },
            entries,
            shown: Vec::new(),
            selected: 0,
            at: (None, None),
            symbols: None,
            note: None,
            searching: None,
            choices: if kind == Kind::Jump {
                self.filter_choices()
            } else {
                Choices::default()
            },
            filter: Filter::default(),
            menu: None,
            _events: events,
        });
        self.filter(cx);
        match kind {
            Kind::Files | Kind::Create => self.read_files(window, cx),
            Kind::Sessions => self.read_sessions(window, cx),
            Kind::Jump | Kind::Agents | Kind::Parent | Kind::ThreadPlace | Kind::MoveTab => {}
        }
    }

    /// The open tabs and the agents, which are listed before anything is typed.
    fn open_tabs_and_agents(&self, cx: &App) -> Vec<(String, Target)> {
        let tabs = self.jump_entries(cx).into_iter();
        let tabs = tabs.filter(|entry| entry.part == Part::Tabs);
        let agents = self.launches().into_iter();
        tabs.map(|entry| (entry.title, entry.target))
            .chain(agents.map(|launch| (launch.name.clone(), Target::Agent(Box::new(launch)))))
            .collect()
    }

    /// What was found, with the pages that fit what is typed: an address that is typed leads, and the visited pages
    /// and a search for the text follow.
    fn with_pages(&self, typed: &str, found: Vec<Found>) -> Vec<Found> {
        let page = |title: String, why: String, url: String| Found {
            part: None,
            title,
            why: Some(why),
            target: Target::Page(url),
        };
        let engine = self.prefs.search_engine;
        let link = &self.prefs.kagi_session_link;
        let url = typed_address(typed, engine, link);
        let is_address = url == address(typed)
            && (typed.contains("://") || typed.contains('.') || typed.starts_with("localhost"));
        let mut rows = Vec::new();
        // A file of that name is what is meant.
        if is_address && !found.iter().any(|row| row.title == typed) {
            rows.push(page(url.clone(), tr("Open URL").to_owned(), url));
        }
        rows.extend(found);
        let visited = self.palette.as_ref().map(|p| p.visited.rows(typed));
        for visit in visited.into_iter().flatten().take(VISITED) {
            let title = Some(visit.title.clone()).filter(|title| !title.is_empty());
            let title = title.unwrap_or_else(|| visit.url.clone());
            rows.push(page(title, tr("Open page").to_owned(), visit.url.clone()));
        }
        if !is_address {
            let title = trf("Search {}", &[engine.title()]);
            let search = engine.search_with(typed, link);
            rows.push(page(title, typed.to_owned(), search));
        }
        rows
    }

    fn read_files(&self, window: &Window, cx: &Context<Self>) {
        if let Some(place) = self.host_workspace() {
            self.read_host_files(place, window, cx);
            return;
        }
        let Some(root) = self.files_root(cx) else {
            return;
        };
        let listed = root.clone();
        let follow = self.prefs.follow_symlinks;
        let listing = cx.background_spawn(async move {
            let mut found = files(&listed);
            if follow {
                follow_links(&listed, &mut found);
            }
            found
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = listing.await;
            let _ = this.update(cx, |this, cx| {
                let lists = |p: &&mut Palette| matches!(p.kind, Kind::Files | Kind::Create);
                if let Some(palette) = this.palette.as_mut().filter(lists) {
                    // After the tabs and the agents, where those are listed.
                    let files = found.iter().map(|f| Target::File(root.join(f)));
                    palette.targets.extend(files);
                    palette.labels.extend(found);
                    this.filter(cx);
                }
            });
        })
        .detach();
    }

    fn read_host_files(&self, place: (String, PathBuf), window: &Window, cx: &Context<Self>) {
        let Some(git) = self.git_of(&place.0) else {
            return;
        };
        let path = place.1.clone();
        let listing = cx.background_spawn(async move { host_files(&git, &path) });
        cx.spawn_in(window, async move |this, cx| {
            let found = listing.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(palette) = this.palette.as_mut().filter(|p| p.kind == Kind::Files) {
                    palette.targets = (found.iter())
                        .map(|file| Target::HostFile {
                            place: place.clone(),
                            file: file.clone(),
                        })
                        .collect();
                    palette.labels = found;
                    this.filter(cx);
                }
            });
        })
        .detach();
    }

    fn read_sessions(&self, window: &Window, cx: &Context<Self>) {
        let listing = self.read_past(cx);
        cx.spawn_in(window, async move |this, cx| {
            let found = listing.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(palette) = this.palette.as_mut().filter(|p| p.kind == Kind::Sessions) {
                    palette.labels = found
                        .iter()
                        .map(|(account, session)| label(session, account.as_deref()))
                        .collect();
                    palette.targets = found
                        .into_iter()
                        .map(|(account, session)| Target::Session {
                            session: Box::new(session),
                            account,
                        })
                        .collect();
                    this.filter(cx);
                }
            });
        })
        .detach();
    }

    /// An `@` typed into the empty field narrows the palette to the bots and is not left in the field. The full-width
    /// one is what an input method for Japanese or Chinese puts there.
    fn narrow_to_bots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.bots.shown().is_some();
        let Some(palette) = &mut self.palette else {
            return;
        };
        let typed = palette.input.read(cx).value();
        if shown && !palette.bots && palette.kind == Kind::Jump && matches!(&*typed, "@" | "＠") {
            palette.bots = true;
            let input = palette.input.clone();
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// Backspace in the empty field leaves the bots; true when it did.
    fn leave_bots(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(palette) = self.palette.as_mut().filter(|p| p.bots) else {
            return false;
        };
        if !palette.input.read(cx).value().is_empty() {
            return false;
        }
        palette.bots = false;
        self.filter(cx);
        true
    }

    /// What is listed while only the bots are.
    fn filter_bots(&mut self, cx: &mut Context<Self>) {
        let botless = self.bots.list.is_empty() && self.bots.groups.is_empty();
        let Some(palette) = &mut self.palette else {
            return;
        };
        let query = palette.input.read(cx).value().trim().to_owned();
        palette.shown = find_bots(&palette.entries, &query);
        let action = |title, target| Found {
            part: None,
            title,
            why: None,
            target,
        };
        palette.note = if botless {
            let browse = tr("Browse templates").to_owned();
            palette.shown.push(action(browse, Target::Templates));
            Some(tr("No bots yet").into())
        } else {
            let unmatched = palette.shown.is_empty() && !query.is_empty();
            let note = unmatched.then(|| trf("No bots match \"{}\"", &[&query]).into());
            if !query.is_empty() {
                // With its `@`, so that it reads as it was typed.
                let text = format!("@{query}");
                let title = trf("Search everything for \"{}\"", &[&text]);
                palette.shown.push(action(title, Target::SearchAll(text)));
            }
            note
        };
        palette.selected = 0;
        cx.notify();
    }

    pub(super) fn filter(&mut self, cx: &mut Context<Self>) {
        if self.palette.as_ref().is_some_and(|p| p.bots) {
            self.filter_bots(cx);
            return;
        }
        let recent = self.recent_in_palette(cx);
        let narrowed = self.narrowed();
        let pages = self.page_rows(cx);
        // A new worktree can be made in the repository that is shown.
        let repository = self.sidebar.repository_of(self.workspace().path.as_ref());
        let Some(palette) = &mut self.palette else {
            return;
        };
        let mut query = palette.input.read(cx).value().trim().to_owned();
        let typed = query.clone();
        palette.at = (None, None);
        palette.symbols = None;
        palette.searching = None;
        palette.note = None;
        if palette.kind == Kind::Files
            && let Some(wanted) = query.strip_prefix('#')
        {
            let wanted = wanted.trim().to_owned();
            self.search_symbols(wanted, cx);
            return;
        }
        // A file that is named that way is asked for as it is.
        if palette.kind == Kind::Files && !palette.labels.contains(&query) {
            let (name, line, column) = location(&query);
            palette.at = (line, column);
            name.to_owned().clone_into(&mut query);
        }
        let typed_page = (palette.kind == Kind::Jump)
            .then(|| website(&query).map(|url| (url, query.clone())))
            .flatten();
        palette.shown = if palette.kind == Kind::Jump {
            find(narrowed.as_deref().unwrap_or(&palette.entries), &query)
        } else {
            ranked(palette, &query, &recent)
        };
        if palette.kind == Kind::Jump {
            palette.shown.extend(pages);
        }
        let searched = (palette.kind == Kind::Jump).then(|| query.clone());
        let pasted = searched.as_deref().and_then(pasted);
        if palette.kind == Kind::Create && !typed.is_empty() {
            let found = std::mem::take(&mut palette.shown);
            let shown = self.with_pages(&typed, found);
            if let Some(palette) = &mut self.palette {
                palette.shown = shown;
                palette.selected = 0;
            }
            cx.notify();
            return;
        }
        if palette.kind == Kind::Jump
            && !query.is_empty()
            && let Some(repository) = repository
        {
            palette.shown.push(Found {
                part: None,
                title: trf("Create worktree “{}”", &[&query]),
                why: None,
                target: Target::NewWorktree {
                    repository,
                    name: query,
                },
            });
        }
        if let Some((url, query)) = typed_page {
            palette.shown.insert(
                0,
                Found {
                    part: None,
                    title: trf("Go to {}", &[&query]),
                    why: Some(tr("Open in a new browser tab").to_owned()),
                    target: Target::GoTo(url),
                },
            );
        }
        if let Some(found) = pasted {
            palette.shown.insert(0, found);
        }
        palette.selected = 0;
        if palette.kind == Kind::ThreadPlace && palette.shown.is_empty() {
            palette.note = Some(tr("No matching workspaces").into());
        }
        cx.notify();
        if let Some(query) = searched {
            self.search_tasks(&query, cx);
        }
    }

    pub(super) fn say_in_palette(&mut self, note: Option<SharedString>, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.palette {
            palette.note = note;
            cx.notify();
        }
    }

    /// List what was found later, above the row that makes a worktree, which stays chosen if it was.
    pub(super) fn add_to_palette(&mut self, rows: Vec<Found>, cx: &mut Context<Self>) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let last = palette.shown.last();
        let before_last = last.is_some_and(|f| matches!(f.target, Target::NewWorktree { .. }));
        let at = palette.shown.len() - usize::from(before_last);
        // Nothing is chosen in place of what the arrows are on.
        if palette.selected >= at && palette.selected > 0 {
            palette.selected += rows.len();
        }
        palette.shown.splice(at..at, rows);
        cx.notify();
    }

    /// The visited pages that have what is typed.
    fn page_rows(&self, cx: &App) -> Vec<Found> {
        let Some(palette) = self.palette.as_ref().filter(|p| p.kind == Kind::Jump) else {
            return Vec::new();
        };
        let typed = palette.input.read(cx).value();
        let pages = self.visited_pages(typed.trim()).into_iter();
        pages
            .map(|(title, url)| Found {
                part: Some(Part::History),
                title: if title.is_empty() { url.clone() } else { title },
                why: Some(url.clone()),
                target: Target::GoTo(url),
            })
            .collect()
    }

    /// The entries of the list to jump with that the filter lets through, when there is one.
    fn narrowed(&self) -> Option<Vec<Entry>> {
        let palette = self.palette.as_ref()?;
        if palette.filter.count() == 0 {
            return None;
        }
        let kept = palette
            .entries
            .iter()
            .filter(|entry| palette.filter.keeps(self.scope_of(&entry.target).as_ref()));
        Some(kept.cloned().collect())
    }

    /// The files of the listed workspace that were shown, the last first.
    fn recent_in_palette(&self, cx: &App) -> Vec<String> {
        let recent = self.host_workspace().map_or_else(
            || {
                let root = self.files_root(cx)?;
                Some(self.editing.recent.of(None, &root))
            },
            |(host, path)| Some(self.editing.recent.of(Some(&host), &path)),
        );
        recent.map_or_default(<[String]>::to_vec)
    }

    /// Open the list of files to search the symbols of the workspace.
    pub(super) fn find_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.open_palette(Kind::Files, window, cx);
        if let Some(palette) = &self.palette {
            let input = palette.input.clone();
            input.update(cx, |input, cx| input.set_value("#", window, cx));
            self.filter(cx);
        }
    }

    fn search_symbols(&mut self, wanted: String, cx: &mut Context<Self>) {
        let root = self
            .workspace()
            .path
            .clone()
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(palette) = &mut self.palette else {
            return;
        };
        palette.shown.clear();
        palette.selected = 0;
        cx.notify();
        if wanted.chars().count() < 2 {
            let said = "Type at least 2 characters after # to search symbols across the workspace.";
            palette.note = Some(tr(said).into());
            return;
        }
        let Some(root) = root else {
            palette.note = Some(tr("No matching symbols.").into());
            return;
        };
        palette.note = Some(tr("Searching symbols...").into());
        palette.symbols = Some(cx.spawn(async move |this, cx| {
            // The one before is given up when more is typed.
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let found = cx
                .background_spawn(async move { symbols(&root, &wanted) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(palette) = &mut this.palette else {
                    return;
                };
                palette.note = found.is_empty().then(|| tr("No matching symbols.").into());
                palette.shown = found
                    .into_iter()
                    .map(|symbol| Found {
                        part: None,
                        title: format!("{}  {}", symbol.kind, symbol.name),
                        why: Some(format!("{}:{}", symbol.relative, symbol.line)),
                        target: Target::Symbol {
                            path: symbol.path,
                            line: symbol.line,
                            column: symbol.column,
                        },
                    })
                    .collect();
                palette.selected = 0;
                cx.notify();
            });
        }));
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.palette
            && !palette.shown.is_empty()
        {
            palette.selected = super::around(palette.selected, step, palette.shown.len());
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(super) fn palette_row(&self) -> Option<usize> {
        self.palette.as_ref().map(|palette| palette.selected)
    }

    /// Home and End: the first row, or the last.
    fn select_end(&mut self, last: bool, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.palette {
            let end = palette.shown.len().saturating_sub(1);
            palette.selected = if last { end } else { 0 };
            cx.notify();
        }
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus_active(window, cx);
    }

    /// Take the row that is chosen. `composer` asks for the dialog of a new workspace for a task, whatever there is
    /// of it already.
    fn choose(&mut self, composer: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((
            at,
            Found {
                part,
                title,
                target,
                ..
            },
        )) = self
            .palette
            .as_ref()
            .and_then(|p| Some((p.at, p.shown.get(p.selected).cloned()?)))
        else {
            return;
        };
        // The palette stays, and searches everything.
        if let Target::SearchAll(text) = target {
            if let Some(palette) = &mut self.palette {
                palette.bots = false;
                let input = palette.input.clone();
                input.update(cx, |input, cx| input.set_value(text, window, cx));
                self.filter(cx);
            }
            return;
        }
        self.close_palette(window, cx);
        match target {
            Target::Workspace(path) => self.show_workspace(Some(path), window, cx),
            Target::Tab { workspace, tab } => {
                if self
                    .workspaces
                    .get(workspace)
                    .is_some_and(|w| tab < w.tabs.len())
                {
                    self.active = workspace;
                    self.show_tab(tab, window, cx);
                }
            }
            Target::File(path) => self.view_file_at(&path, at.0, at.1, window, cx),
            Target::HostFile { place, file } => {
                let at = at.0.map(|line| (line, at.1.unwrap_or(1)));
                self.open_host_file(place, file, at, window, cx);
            }
            Target::Symbol { path, line, column } => {
                self.view_file_at(&path, Some(line), Some(column), window, cx);
            }
            Target::Agent(launch) => self.start_agent(*launch, window, cx),
            Target::Session { session, account } => {
                self.resume_session(account.as_deref(), &session, window, cx);
            }
            Target::PluginCommand(action) => self.run_plugin_command(&action, window, cx),
            Target::PluginPanel(action) => self.open_panel(action, window, cx),
            Target::Page(url) => self.open_in_browser(url, window, cx),
            Target::Parent(parent) => self.take_parent(parent, window, cx),
            Target::ThreadPlace(path) => self.new_thread(path, window, cx),
            Target::MovePage(kept) => {
                if let Some(page) = self.sidebar.tab_moves.asked_page.take() {
                    self.move_page(&page, &kept, window, cx);
                }
            }
            Target::MoveTab(to) => {
                if let Some(tab) = self.sidebar.tab_moves.asked.take() {
                    self.move_tab_to_workspace(tab, to, window, cx);
                } else if let Some(page) = self.sidebar.tab_moves.asked_page.take() {
                    self.move_page_to_workspace(&page, &to, window, cx);
                }
            }
            Target::NewWorktree { repository, name } => {
                self.compose_worktree(repository, name, window, cx);
            }
            Target::Task(link) => {
                // A pasted address has no part: it is offered as a row that makes a workspace.
                let listed = (part == Some(Part::Tasks)).then_some(title);
                self.take_task(link, listed, composer, window, cx);
            }
            action => self.jump_action(action, window, cx),
        }
    }

    /// Open a file in the editor of the user, in a new tab.
    pub(super) fn open_file(
        &mut self,
        path: &Path,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut arguments = vec![
            "-c".to_owned(),
            self.editor.to_owned(),
            "orcxide".to_owned(),
            path.to_string_lossy().into_owned(),
        ];
        arguments.extend(line.map(|line| line.to_string()));
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), arguments)),
            working_directory: self.workspace().path.clone(),
        };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        self.open_tab(options, self.active_pane(), window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = name;
        }
        self.remember();
    }

    fn part_heading(part: Part, typed: bool, cx: &Context<Self>) -> AnyElement {
        div()
            .flex_none()
            .px_2()
            .pt_2()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(cx.theme().muted_foreground)
            .child(tr(part.heading(typed)))
            .into_any_element()
    }

    fn found_row(
        &self,
        index: usize,
        found: &Found,
        selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        // Bots and their group chats have their faces before them, as in Orca.
        let lead = match &found.target {
            Target::Bot(folder) => self.palette_face(folder, cx),
            Target::Group(id) => self.palette_faces(*id, cx),
            Target::Template(id) => Template::with_id(id).map(|template| {
                let picture = mascot(template).size_4().rounded_sm().flex_none();
                picture.into_any_element()
            }),
            _ => None,
        };
        // A past session also says when it was and what was said last.
        let past = match &found.target {
            Target::Session { session, .. } => Some(session),
            _ => None,
        };
        let title = found.title.clone();
        let row = div()
            .id(("choice", index))
            .debug_selector(move || format!("choice-{index}"))
            .flex_none()
            .px_2()
            .py_1()
            .rounded_md()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().accent));
        let small = |text: String| div().truncate().text_xs().opacity(0.6).child(text);
        match past {
            None => {
                let text = div()
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .children(found.why.clone().map(small));
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(lead)
                        .child(text),
                )
            }
            Some(session) => row
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(title))
                        .child(
                            div()
                                .flex_none()
                                .opacity(0.6)
                                .child(time_ago(session.modified, super::now())),
                        ),
                )
                .child(small(session.preview.clone())),
        }
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(palette) = &mut this.palette {
                palette.selected = index;
            }
            this.choose(false, window, cx);
        }))
        .into_any_element()
    }

    pub(super) fn palette(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let palette = self.palette.as_ref()?;
        let menu = self.filter_menu(cx);
        let first = palette.selected.saturating_sub(ROWS - 1);
        let typed = !palette.input.read(cx).value().trim().is_empty();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut under = None;
        // The menu of the filter is shown in place of what was found.
        let found = if menu.is_some() { 0 } else { ROWS };
        for (index, found) in palette.shown.iter().enumerate().skip(first).take(found) {
            if found.part != under {
                under = found.part;
                rows.extend(under.map(|part| Self::part_heading(part, typed, cx)));
            }
            rows.push(self.found_row(index, found, index == palette.selected, cx));
        }
        Some(
            div()
                .absolute()
                .top_8()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(560.))
                        .p_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .shadow_lg()
                        .text_sm()
                        // Tab would else take the keys to the next control of the window.
                        .capture_action(cx.listener(|this, _: &Backspace, _, cx| {
                            if this.leave_bots(cx) {
                                cx.stop_propagation();
                            }
                        }))
                        .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                            cx.stop_propagation();
                            this.open_filter_menu(window, cx);
                        }))
                        .key_context("Palette")
                        .on_action(cx.listener(|this, _: &PaletteUp, _, cx| {
                            this.move_selection(-1, cx);
                        }))
                        .on_action(cx.listener(|this, _: &PaletteDown, _, cx| {
                            this.move_selection(1, cx);
                        }))
                        .on_action(cx.listener(|this, _: &PaletteFirst, _, cx| {
                            this.select_end(false, cx);
                        }))
                        .on_action(cx.listener(|this, _: &PaletteLast, _, cx| {
                            this.select_end(true, cx);
                        }))
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if this.filter_key(event, window, cx) {
                                cx.stop_propagation();
                                return;
                            }
                            match event.keystroke.key.as_str() {
                                "escape" => this.close_palette(window, cx),
                                "up" => this.move_selection(-1, cx),
                                "down" => this.move_selection(1, cx),
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .children(palette.bots.then(|| {
                                    div()
                                        .debug_selector(|| "palette-bots".to_owned())
                                        .px_2()
                                        .rounded_md()
                                        .bg(cx.theme().secondary)
                                        .child(tr("Bots"))
                                }))
                                .child(div().flex_1().min_w_0().child(Input::new(&palette.input)))
                                .children(
                                    (!palette.bots)
                                        .then(|| self.palette_filter_button(cx))
                                        .flatten(),
                                ),
                        )
                        .children(self.filter_chips(cx))
                        .children(menu)
                        .children(rows)
                        .children(palette.note.clone().map(|note| {
                            div()
                                .debug_selector(|| "palette-note".into())
                                .px_2()
                                .py_2()
                                .opacity(0.6)
                                .child(note)
                        })),
                ),
        )
    }
}
/// What the enabled plugins can be asked for, as the palette lists it.
pub(super) fn plugin_actions() -> Vec<(String, Target)> {
    let mut listed = Vec::new();
    for plugin in plugins::enabled() {
        let label = |title: &str| format!("{}: {title}", plugin.name);
        for action in plugin.manifest.commands {
            listed.push((label(&action.title), Target::PluginCommand(action)));
        }
        for action in plugin.manifest.panels {
            listed.push((label(&action.title), Target::PluginPanel(action)));
        }
    }
    listed
}

/// The rows of a list that is ranked by its labels, best first.
fn ranked(palette: &Palette, query: &str, recent: &[String]) -> Vec<Found> {
    let mut order = rank(query, &palette.labels);
    if palette.kind == Kind::Files {
        order = recent_first(order, &palette.labels, recent);
    }
    // Sessions are also found by what was said in them, after those found by their title.
    if palette.kind == Kind::Sessions && !query.is_empty() {
        let wanted = query.to_lowercase();
        let said = palette.targets.iter().enumerate().filter(|(at, target)| {
            !order.contains(at)
                && matches!(target, Target::Session { session, .. } if session.text.contains(&wanted))
        });
        let said: Vec<usize> = said.map(|(at, _)| at).collect();
        order.extend(said);
    }
    order
        .into_iter()
        .take(100)
        .map(|at| Found {
            part: None,
            title: palette.labels[at].clone(),
            why: match &palette.targets[at] {
                _ if palette.kind != Kind::Create => None,
                Target::Tab { .. } => Some(tr("Switch to tab").to_owned()),
                Target::Agent(_) => Some(tr("Launch agent").to_owned()),
                _ => Some(tr("Open file").to_owned()),
            },
            target: palette.targets[at].clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::location;

    #[test]
    fn a_line_and_a_column_are_taken_from_what_is_asked() {
        assert_eq!(location("src/a.rs"), ("src/a.rs", None, None));
        assert_eq!(location("src/a.rs:12"), ("src/a.rs", Some(12), None));
        assert_eq!(location("src/a.rs:12:3:"), ("src/a.rs", Some(12), Some(3)));
        for as_it_is in ["a.rs:0", "a.rs:x", ":3", "C:3", "a::3"] {
            assert_eq!(location(as_it_is), (as_it_is, None, None));
        }
    }
}
