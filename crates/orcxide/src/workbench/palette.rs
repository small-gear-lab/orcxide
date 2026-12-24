//! The list that opens over the window: to jump to a workspace or a tab, or to open a file.

use crate::i18n::{tr, trf};
use crate::plugins::{self, Action};
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Session, files, rank};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use super::details::name_of;
use super::past::time_ago;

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

/// How many rows are shown at once.
const ROWS: usize = 14;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Workspace(PathBuf),
    Tab {
        workspace: usize,
        tab: usize,
    },
    File(PathBuf),
    Agent(crate::launch::Launch),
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Jump,
    Files,
    Agents,
    Sessions,
}

pub(super) struct Palette {
    kind: Kind,
    input: Entity<InputState>,
    /// What can be chosen, with the words that are searched.
    targets: Vec<Target>,
    labels: Vec<String>,
    /// What fits the query, best first.
    shown: Vec<(String, Target)>,
    selected: usize,
    _events: Subscription,
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn palette_selection(&self) -> Option<usize> {
        self.palette.as_ref().map(|palette| palette.selected)
    }

    pub(super) fn open_palette(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.as_ref().is_some_and(|p| p.kind == kind) {
            self.close_palette(window, cx);
            return;
        }
        let placeholder = match kind {
            Kind::Jump => tr("Jump to a workspace or a tab"),
            Kind::Files => tr("Open a file"),
            Kind::Agents => tr("Start an agent"),
            Kind::Sessions => tr("Resume a session"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.filter(cx),
            InputEvent::PressEnter { .. } => this.choose(window, cx),
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let entries = match kind {
            Kind::Jump => self
                .places(cx)
                .into_iter()
                .chain(plugin_actions())
                .collect(),
            Kind::Files | Kind::Sessions => Vec::new(),
            Kind::Agents => self
                .launches()
                .into_iter()
                .chain(self.chores())
                .map(|launch| (launch.name.clone(), Target::Agent(launch)))
                .collect(),
        };
        let (labels, targets) = entries.into_iter().unzip();
        self.palette = Some(Palette {
            kind,
            input,
            targets,
            labels,
            shown: Vec::new(),
            selected: 0,
            _events: events,
        });
        self.filter(cx);
        match kind {
            Kind::Files => self.read_files(window, cx),
            Kind::Sessions => self.read_sessions(window, cx),
            Kind::Jump | Kind::Agents => {}
        }
    }

    /// The workspaces, the one used last first, and then the tabs.
    fn places(&self, cx: &App) -> Vec<(String, Target)> {
        let mut workspaces: Vec<(usize, String, PathBuf)> = Vec::new();
        for project in &self.sidebar.projects {
            for worktree in &project.worktrees {
                let name = &project.repository.name;
                let shown = name_of(project, worktree);
                let label = if shown == *name {
                    shown
                } else {
                    format!("{name}/{shown}")
                };
                let age = self
                    .recent
                    .iter()
                    .position(|path| *path == worktree.path)
                    .unwrap_or(usize::MAX);
                workspaces.push((age, label, worktree.path.clone()));
            }
        }
        // The one that is shown is not somewhere to go.
        workspaces.retain(|(_, _, path)| Some(path) != self.workspace().path.as_ref());
        workspaces.sort_by_key(|(age, ..)| *age);
        let mut places: Vec<_> = workspaces
            .into_iter()
            .map(|(_, label, path)| (label, Target::Workspace(path)))
            .collect();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            let location = workspace
                .path
                .as_ref()
                .and_then(|path| path.file_name())
                .map_or_default(|name| format!(" — {}", name.to_string_lossy()));
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let title = self.tab_title(tab, index, cx);
                places.push((
                    format!("{title}{location}"),
                    Target::Tab {
                        workspace: at,
                        tab: index,
                    },
                ));
            }
        }
        places
    }

    fn read_files(&self, window: &Window, cx: &Context<Self>) {
        let Some(root) = self
            .workspace()
            .path
            .clone()
            .or_else(|| self.active_view()?.read(cx).working_directory())
        else {
            return;
        };
        let listed = root.clone();
        let listing = cx.background_spawn(async move { files(&listed) });
        cx.spawn_in(window, async move |this, cx| {
            let found = listing.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(palette) = this.palette.as_mut().filter(|p| p.kind == Kind::Files) {
                    palette.targets = found.iter().map(|f| Target::File(root.join(f))).collect();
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

    fn filter(&mut self, cx: &mut Context<Self>) {
        // A new worktree can be made in the repository that is shown.
        let repository = self.sidebar.repository_of(self.workspace().path.as_ref());
        let Some(palette) = &mut self.palette else {
            return;
        };
        let query = palette.input.read(cx).value().trim().to_owned();
        let mut order = rank(&query, &palette.labels);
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
        palette.shown = order
            .into_iter()
            .take(100)
            .map(|at| (palette.labels[at].clone(), palette.targets[at].clone()))
            .collect();
        if palette.kind == Kind::Jump
            && !query.is_empty()
            && let Some(repository) = repository
        {
            palette.shown.push((
                trf("Create worktree “{}”", &[&query]),
                Target::NewWorktree {
                    repository,
                    name: query,
                },
            ));
        }
        palette.selected = 0;
        cx.notify();
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.palette
            && !palette.shown.is_empty()
        {
            palette.selected = super::around(palette.selected, step, palette.shown.len());
            cx.notify();
        }
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus_active(window, cx);
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, target)) = self
            .palette
            .as_ref()
            .and_then(|p| p.shown.get(p.selected).cloned())
        else {
            return;
        };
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
            Target::File(path) => self.open_file(&path, None, window, cx),
            Target::Agent(launch) => self.start_agent(launch, window, cx),
            Target::Session { session, account } => {
                self.resume_session(account.as_deref(), &session, window, cx);
            }
            Target::PluginCommand(action) => self.run_plugin_command(&action, window, cx),
            Target::PluginPanel(action) => self.open_panel(action, window, cx),
            Target::NewWorktree { repository, name } => {
                self.create_worktree(repository, name, window, cx);
            }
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

    pub(super) fn palette(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let palette = self.palette.as_ref()?;
        let first = palette.selected.saturating_sub(ROWS - 1);
        let rows = palette.shown.iter().enumerate().skip(first).take(ROWS).map(
            |(index, (label, target))| {
                // A past session also says when it was and what was said last.
                let past = match target {
                    Target::Session { session, .. } => Some(session),
                    _ => None,
                };
                div()
                    .id(("choice", index))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(index == palette.selected, |row| row.bg(cx.theme().accent))
                    .map(|row| match past {
                        None => row.child(label.clone()),
                        Some(session) => row
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                                    .child(
                                        div()
                                            .flex_none()
                                            .opacity(0.6)
                                            .child(time_ago(session.modified, super::now())),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .opacity(0.6)
                                    .child(session.preview.clone()),
                            ),
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(palette) = &mut this.palette {
                            palette.selected = index;
                        }
                        this.choose(window, cx);
                    }))
            },
        );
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
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "escape" => this.close_palette(window, cx),
                                "up" => this.move_selection(-1, cx),
                                "down" => this.move_selection(1, cx),
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(Input::new(&palette.input))
                        .children(rows),
                ),
        )
    }
}
/// What the enabled plugins can be asked for, as the palette lists it.
fn plugin_actions() -> Vec<(String, Target)> {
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
