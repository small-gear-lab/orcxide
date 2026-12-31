// The unified sidebar and its start page follow Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/sidebar/threads/unified/unified-thread-rows.ts
//   src/renderer/src/components/sidebar/threads/unified/UnifiedSidebarOptionItems.tsx
//   src/shared/settings/unified-sidebar-view.ts
//   src/renderer/src/components/sidebar/threads/unified/plain-terminal-threads.ts
//   src/renderer/src/components/sidebar/threads/unified/ThreadReviewMark.tsx
//   src/renderer/src/components/start-page/
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! With "Unified sidebar" on, the threads are listed with their workspaces in one list, and "New" opens a start
//! page: a first message, and where it is to be worked on.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::{NewWorktree, creature_name};
use serde::{Deserialize, Serialize};

use super::dialog::button;
use super::listing::Head;
use super::threads::Row;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::status::Status;

/// The threads under one heading that are listed before "Show more".
const MAX: usize = 6;

/// What the threads are listed under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Under {
    #[default]
    Project,
    AgentStatus,
    None,
}

const UNDER: [(Under, &str); 3] = [
    (Under::Project, "Project"),
    (Under::AgentStatus, "Agent status"),
    (Under::None, "None"),
];

/// How the list is arranged, kept with the window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Choices {
    pub(super) under: Under,
    /// The threads alone, without a row for each workspace.
    pub(super) threads_only: bool,
    /// The pull request of a thread's workspace is left off its row.
    pub(super) hide_reviews: bool,
    /// What is listed besides what always is.
    pub(super) also: BTreeSet<Also>,
}

/// What the list holds only when asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Also {
    /// Terminals that run no agent.
    PlainTerminals,
    /// Closed threads under their workspaces; with threads alone they always are.
    ClosedThreads,
}

/// The page that "New" opens.
pub(super) struct StartPage {
    pub(super) message: Entity<TextareaState>,
    /// The project to work in; none for the folder of threads that belong to no project.
    pub(super) project: Option<PathBuf>,
    pub(super) new_workspace: bool,
    /// Listens for Enter in the message.
    _events: Subscription,
}

/// A terminal that runs no agent, as the list shows it.
struct Shell {
    workspace: PathBuf,
    pane: Id,
    title: String,
}

/// The list as it is drawn.
#[derive(Default)]
struct List {
    rows: Vec<AnyElement>,
    /// The threads that are among the rows, which are numbered by it.
    threads: usize,
    /// The plain terminals that have no row yet.
    shells: Vec<Shell>,
}

/// What the list holds between two drawings.
#[derive(Default)]
pub(super) struct Unified {
    /// The headings whose threads are all listed.
    opened: BTreeSet<String>,
    pub(super) start: Option<StartPage>,
}

/// The heading of the lane that a thread of `status` stands in, and its place among the lanes.
const fn lane(status: Option<Status>) -> (usize, &'static str) {
    match status {
        Some(Status::Waiting | Status::Failed) => (0, "Needs you"),
        Some(Status::Working | Status::Running) => (1, "Working"),
        Some(Status::Done) | None => (2, "Ready"),
    }
}

impl Workbench {
    pub(super) const fn unified(&self) -> bool {
        self.prefs.unified_sidebar
    }

    /// The threads under one heading: the first of them, and past those the one in front and those that wait.
    fn capped_threads(&self, list: &mut List, key: &str, threads: &[&Row], cx: &Context<Self>) {
        let open = self.sidebar.unified.opened.contains(key);
        let front = self.active_pane();
        let keeps = |at: usize, row: &Row| {
            open || threads.len() <= MAX + 1
                || at < MAX
                || row.needs_the_eye()
                || front.is_some() && row.pane() == front
        };
        let mut shown = 0;
        for (at, row) in threads.iter().enumerate() {
            if keeps(at, row) {
                shown += 1;
                self.listed_thread(list, row, cx);
            }
        }
        if shown < threads.len() || open && threads.len() > MAX + 1 {
            let key = key.to_owned();
            let said = if open {
                tr("Show less").to_owned()
            } else {
                trf("Show {} more", &[&(threads.len() - shown).to_string()])
            };
            list.rows.push(
                div()
                    .id(SharedString::from(format!("unified-more-{key}")))
                    .debug_selector(|| "unified-more".to_owned())
                    .px_4()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(cx.theme().muted_foreground)
                    .child(said)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let opened = &mut this.sidebar.unified.opened;
                        if !opened.remove(&key) {
                            opened.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
    }

    fn listed_thread(&self, list: &mut List, row: &Row, cx: &Context<Self>) {
        list.rows.push(self.thread_row(list.threads, row, cx));
        list.threads += 1;
    }

    /// The terminals of this window that no thread speaks for.
    fn plain_terminals(&self, cx: &Context<Self>) -> Vec<Shell> {
        if !self.kept.view.unified.also.contains(&Also::PlainTerminals) {
            return Vec::new();
        }
        let threads = self.kept.threads.all();
        let spoken: BTreeSet<Id> = threads.filter_map(Row::pane).collect();
        let workers = self.worker_sessions();
        let mut shells = Vec::new();
        for workspace in &self.workspaces {
            let Some(path) = &workspace.path else {
                continue;
            };
            let tabs = workspace.tabs.iter();
            for tab in tabs.filter(|tab| !self.is_worker(tab, &workers)) {
                let plain = |pane: &Id| {
                    let held = self.panes.get(pane);
                    held.is_some_and(|held| held.recognised.is_none()) && !spoken.contains(pane)
                };
                if tab.agent.is_some() {
                    continue;
                }
                let panes = tab.layout.panes().into_iter().filter(plain);
                shells.extend(panes.map(|pane| Shell {
                    workspace: path.clone(),
                    pane,
                    title: self.pane_title(pane, cx).0,
                }));
            }
        }
        shells
    }

    /// The rows of the plain terminals of `path`, or of all that are left.
    fn shell_rows(list: &mut List, path: Option<&Path>, cx: &Context<Self>) {
        let here = |shell: &mut Shell| path.is_none_or(|path| shell.workspace == path);
        for shell in list.shells.extract_if(.., here).collect::<Vec<_>>() {
            let (path, pane) = (shell.workspace, shell.pane);
            list.rows.push(
                div()
                    .id(("unified-terminal", pane))
                    .debug_selector(|| "unified-terminal".to_owned())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .py_1()
                    .pl_4()
                    .pr_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .child(Icon::new(IconName::SquareTerminal).xsmall())
                    .child(div().flex_1().truncate().child(shell.title))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_thread_pane(path.clone(), pane, window, cx);
                    }))
                    .into_any_element(),
            );
        }
    }

    fn unified_heading(rows: &mut Vec<AnyElement>, said: &str, count: usize, cx: &Context<Self>) {
        rows.push(
            div()
                .flex()
                .flex_none()
                .gap_1()
                .px_4()
                .pt_2()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(said.to_owned())
                .child(div().opacity(0.6).child(count.to_string()))
                .into_any_element(),
        );
    }

    /// Projects, their workspaces and the threads of those.
    fn under_projects(&self, open: &[Row], list: &mut List, cx: &Context<Self>) {
        let cards = !self.kept.view.unified.threads_only;
        let active = self.workspace().path.as_ref();
        let active = active.filter(|_| !self.nothing_here());
        let projects = &self.sidebar.projects;
        let of = |path: &Path| -> Vec<&Row> {
            let in_it = |row: &&Row| row.workspace() == path;
            open.iter().filter(in_it).collect()
        };
        // Threads of no project stand first, without a heading.
        let listed = |row: &&Row| {
            let mut worktrees = projects.iter().flat_map(|p| &p.worktrees);
            !worktrees.any(|w| w.path == row.workspace())
        };
        let loose: Vec<&Row> = open.iter().filter(listed).collect();
        self.capped_threads(list, "no-project", &loose, cx);
        for group in self.groups(cx) {
            let key = group.head.key(projects);
            let closed = self.kept.view.list.folded.contains(&key);
            if let Head::Project(number) = group.head {
                list.rows.push(self.project_row(number, closed, cx));
            }
            if closed {
                continue;
            }
            let mut threads = Vec::new();
            for &entry in &group.entries {
                let path = &projects[entry.project].worktrees[entry.place].path;
                let shown = active == Some(path);
                let own = of(path);
                // Without cards, the workspace you are in still says where you are while it has no thread.
                if cards || shown && own.is_empty() {
                    list.rows
                        .push(self.workspace_row(entry, group.head, shown, cx));
                }
                if cards {
                    let key = path.display().to_string();
                    self.capped_threads(list, &key, &own, cx);
                    Self::shell_rows(list, Some(path), cx);
                } else {
                    threads.extend(own);
                }
            }
            threads.sort_by_key(|row| std::cmp::Reverse(row.at()));
            self.capped_threads(list, &key, &threads, cx);
        }
    }

    /// The one list of the sidebar.
    pub(super) fn unified_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut list = List {
            shells: self.plain_terminals(cx),
            ..List::default()
        };
        let chosen = &self.kept.view.unified;
        // Beside the workspaces a closed thread is listed when asked for, or while it wants a look.
        let listed = |row: &&Row| {
            chosen.threads_only
                || chosen.also.contains(&Also::ClosedThreads)
                || row.pane().is_some()
                || row.needs_the_eye()
        };
        let (open, done) = self.kept.threads.listed();
        let open: Vec<Row> = open.iter().filter(listed).cloned().collect();
        let done: Vec<&Row> = done.iter().filter(listed).collect();
        match chosen.under {
            Under::Project => self.under_projects(&open, &mut list, cx),
            Under::None => {
                for row in &open {
                    self.listed_thread(&mut list, row, cx);
                }
            }
            Under::AgentStatus => {
                for wanted in 0..3 {
                    let lane_of = |row: &&Row| lane(row.status()).0 == wanted;
                    let own: Vec<&Row> = open.iter().filter(lane_of).collect();
                    let Some(first) = own.first() else {
                        continue;
                    };
                    let said = lane(first.status()).1;
                    Self::unified_heading(&mut list.rows, tr(said), own.len(), cx);
                    self.capped_threads(&mut list, said, &own, cx);
                }
            }
        }
        // Those with no workspace to stand under.
        Self::shell_rows(&mut list, None, cx);
        self.unified_snoozed(&mut list, cx);
        if !done.is_empty() {
            let shown = self.kept.threads.done_shown();
            list.rows.push(
                div()
                    .id("unified-done")
                    .debug_selector(|| "unified-done".to_owned())
                    .flex()
                    .flex_none()
                    .gap_1()
                    .px_4()
                    .pt_2()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Done"))
                    .child(done.len().to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.kept.threads.toggle_done();
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if shown {
                for row in done {
                    self.listed_thread(&mut list, row, cx);
                }
            }
        }
        list.rows
    }

    fn unified_snoozed(&self, list: &mut List, cx: &Context<Self>) {
        let (snoozed, shown) = self.kept.threads.snoozed();
        if snoozed.is_empty() {
            return;
        }
        list.rows.push(
            div()
                .id("unified-snoozed")
                .debug_selector(|| "unified-snoozed".to_owned())
                .flex()
                .flex_none()
                .gap_1()
                .px_4()
                .pt_2()
                .text_xs()
                .cursor_pointer()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Snoozed"))
                .child(snoozed.len().to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kept.threads.toggle_snoozed();
                    cx.notify();
                }))
                .into_any_element(),
        );
        if shown {
            for row in snoozed {
                self.listed_thread(list, row, cx);
            }
        }
    }

    /// What the list shows beside and on the rows of the threads.
    fn list_parts(workbench: &WeakEntity<Self>, this: &Self, mut menu: PopupMenu) -> PopupMenu {
        let chosen = this.kept.view.unified.clone();
        let also = |said: &'static str, what: Also| {
            let of = workbench.clone();
            let item = PopupMenuItem::new(tr(said)).checked(chosen.also.contains(&what));
            item.on_click(move |_, _, cx| {
                let _ = of.update(cx, |this, cx| {
                    this.arrange_window(
                        |view| {
                            if !view.unified.also.remove(&what) {
                                view.unified.also.insert(what);
                            }
                        },
                        cx,
                    );
                });
            })
        };
        let terminals = also("Plain terminals", Also::PlainTerminals);
        menu = menu.separator();
        if !chosen.threads_only {
            let closed = also("Closed threads", Also::ClosedThreads);
            return menu.item(terminals).item(closed);
        }
        menu = menu.label(tr("Thread display"));
        menu = Self::part_items(workbench, &this.kept.view.thread_display, menu);
        let of = workbench.clone();
        let reviews = PopupMenuItem::new(tr("PR/MR")).checked(!chosen.hide_reviews);
        let reviews = reviews.on_click(move |_, _, cx| {
            let _ = of.update(cx, |this, cx| {
                this.arrange_window(
                    |view| view.unified.hide_reviews = !view.unified.hide_reviews,
                    cx,
                );
            });
        });
        menu.item(reviews).item(terminals)
    }

    /// "New" and the options of the list, above it.
    pub(super) fn unified_bar(cx: &Context<Self>) -> Div {
        let workbench = cx.weak_entity();
        let options = Button::new("unified-options")
            .ghost()
            .xsmall()
            .label(tr("View"))
            .dropdown_menu(move |mut menu, _, cx| {
                let Some(this) = workbench.upgrade() else {
                    return menu;
                };
                let chosen = this.read(cx).kept.view.unified.clone();
                menu = menu.label(tr("Show"));
                for (threads_only, said) in [(true, "Threads"), (false, "Workspaces")] {
                    let of = workbench.clone();
                    let item =
                        PopupMenuItem::new(tr(said)).checked(chosen.threads_only == threads_only);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = of.update(cx, |this, cx| {
                            this.arrange_window(|v| v.unified.threads_only = threads_only, cx);
                        });
                    }));
                }
                menu = menu.separator().label(tr("Group by"));
                for (under, said) in UNDER {
                    let of = workbench.clone();
                    let item = PopupMenuItem::new(tr(said)).checked(chosen.under == under);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        let _ = of.update(cx, |this, cx| {
                            this.arrange_window(|view| view.unified.under = under, cx);
                        });
                    }));
                }
                Self::list_parts(&workbench, this.read(cx), menu)
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px_3()
            .child(
                button("unified-new", tr("New"), true, cx)
                    .debug_selector(|| "unified-new".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.open_start_page(window, cx))),
            )
            .child(
                div()
                    .debug_selector(|| "unified-options".to_owned())
                    .child(options),
            )
    }

    /// The project of the workspace that is shown.
    fn project_here(&self) -> Option<PathBuf> {
        let here = self.workspace().path.as_ref()?;
        let holds =
            |project: &&orcxide_core::Project| project.worktrees.iter().any(|w| &w.path == here);
        let project = self.sidebar.projects.iter().find(holds)?;
        Some(project.repository.path.clone())
    }

    pub(super) fn open_start_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .placeholder(tr("What do you want to work on?"))
                .submit_on_enter(true)
        });
        let events = cx.subscribe_in(&message, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.start_from_page(window, cx);
            }
        });
        message.update(cx, |message, cx| message.focus(window, cx));
        // The project you are in, else the first one.
        let first = || self.sidebar.projects.first();
        let project = self
            .project_here()
            .or_else(|| first().map(|p| p.repository.path.clone()));
        // As in Orca, a chat starts in a new workspace while workspaces are listed, else where you were.
        let new_workspace = !self.kept.view.unified.threads_only && project.is_some();
        self.sidebar.unified.start = Some(StartPage {
            message,
            project,
            new_workspace,
            _events: events,
        });
        self.overlay = Some(Overlay::StartPage);
        self.record_page(Overlay::StartPage);
        cx.notify();
    }

    fn close_start_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.unified.start = None;
        if self.overlay == Some(Overlay::StartPage) {
            self.overlay = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Start the default agent with what was written, where the page says.
    pub(super) fn start_from_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.sidebar.unified.start else {
            return;
        };
        let message = page.message.read(cx).value().trim().to_owned();
        let (project, new_workspace) = (page.project.clone(), page.new_workspace);
        let Some(name) = self.default_agent_name() else {
            let why = "Choose an available default agent in Settings to start a thread.";
            self.sidebar.report(tr(why).to_owned());
            cx.notify();
            return;
        };
        let Some(mut launch) = self.launches().into_iter().find(|l| l.name == name) else {
            return;
        };
        launch.prompt = Some(message).filter(|message| !message.is_empty());
        self.close_start_page(window, cx);
        match project {
            Some(repository) if new_workspace => {
                self.start_in_new_workspace(repository, launch, window, cx);
            }
            project => {
                // Where you were in that project, or its own folder.
                let here = self.project_here();
                let path = if project.is_some() && here == project {
                    self.workspace().path.clone()
                } else {
                    project.or_else(|| self.kept.threads.home_folder())
                };
                let Some(path) = path.filter(|path| path.is_dir()) else {
                    self.sidebar.report(tr("Could not open Home.").to_owned());
                    cx.notify();
                    return;
                };
                self.enter_workspace(Some(path));
                self.start_agent(launch, window, cx);
                self.note_threads(cx);
            }
        }
    }

    fn start_in_new_workspace(
        &mut self,
        repository: PathBuf,
        launch: crate::launch::Launch,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let taken: Vec<String> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|p| &p.worktrees)
            .filter_map(|w| Some(w.path.file_name()?.to_string_lossy().into_owned()))
            .collect();
        let name = creature_name(|name| taken.iter().any(|one| one == name));
        self.make_for_start(
            repository,
            NewWorktree {
                name,
                ..NewWorktree::default()
            },
            launch,
            window,
            cx,
        );
    }

    pub(super) fn start_page_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let page = self.sidebar.unified.start.as_ref()?;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let choice = |id: SharedString, said: String, chosen: bool| {
            let selector = id.to_string();
            button(id, said, chosen, cx).debug_selector(move || selector)
        };
        let projects = self.sidebar.projects.iter().enumerate();
        let projects = projects.map(|(at, project)| {
            let path = project.repository.path.clone();
            let chosen = page.project.as_ref() == Some(&path);
            let id = SharedString::from(format!("start-project-{at}"));
            choice(id, project.repository.name.clone(), chosen).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(page) = &mut this.sidebar.unified.start {
                        page.project = Some(path.clone());
                        cx.notify();
                    }
                },
            ))
        });
        let none = choice(
            "start-home".into(),
            tr("Home").to_owned(),
            page.project.is_none(),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(page) = &mut this.sidebar.unified.start {
                page.project = None;
                cx.notify();
            }
        }));
        let places = page.project.is_some().then(|| {
            [(false, "Last workspace"), (true, "New workspace")].map(|(new, said)| {
                let id = SharedString::from(if new { "start-new" } else { "start-last" });
                choice(id, tr(said).to_owned(), page.new_workspace == new).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(page) = &mut this.sidebar.unified.start {
                            page.new_workspace = new;
                            cx.notify();
                        }
                    },
                ))
            })
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_start_page(window, cx);
                }
            }))
            .child(Textarea::new(&page.message))
            .child(heading("Project"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(none)
                    .children(projects),
            )
            .children(places.map(|places| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading("Start in"))
                    .child(div().flex().gap_1().children(places))
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("start-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_start_page(window, cx)),
                    ))
                    .child(
                        button("start-send", tr("Start"), true, cx)
                            .debug_selector(|| "start-send".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_from_page(window, cx);
                            })),
                    ),
            );
        Some(body.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{Status, lane};

    #[test]
    fn threads_that_wait_stand_before_those_at_work_and_those_that_are_ready() {
        assert!(lane(Some(Status::Waiting)).0 < lane(Some(Status::Working)).0);
        assert!(lane(Some(Status::Working)).0 < lane(None).0);
    }
}
