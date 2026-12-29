//! The files and the changes of a workspace on a host.

use crate::look::code_colored;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{Diff, DiffFile, DiffParseOptions, DiffState};
use gpui_kit::component::input::{Editor, Position, TextareaState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, Error, Git, Scope, changed_files_with, file_patches_with};

use super::Workbench;
use super::commit::{Status, status};
use super::edit::{Expected, Key as HostKey};
use super::files;
use crate::i18n::tr;
use crate::remotes::{Over, Remote, clean};
use crate::workbench::Overlay;
use crate::workbench::dialog::button;
use crate::workbench::explorer::{Row, rows};
use crate::workbench::file_view::{self, Save};

/// A list this long is enough to look through; the rest is left out.
const PATHS: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum Tab {
    Files,
    Changes,
}

/// What is beside the list.
enum Content {
    Nothing,
    Loading,
    /// A file, in the editor of its draft.
    Editor(HostKey),
    Diff(Entity<DiffState>),
    /// Not text, too large, or a link.
    Unshown,
    /// A diff too large to be drawn.
    Large(orcxide_core::LargeDiff),
    Failed(SharedString),
}

pub(in crate::workbench) struct HostView {
    pub(super) remote: Remote,
    pub(super) path: PathBuf,
    tab: Tab,
    scope: Scope,
    pub(super) files: Vec<String>,
    changed: Vec<ChangedFile>,
    /// What `git status` says, for the changes that are not committed.
    status: Status,
    /// Set while the host does what a button asked.
    pub(super) working: bool,
    pub(super) said: Option<SharedString>,
    /// The field where the name of a file is typed, in the tree.
    pub(super) naming: Option<files::Naming>,
    /// The line and column to show once the file is read.
    pub(super) at: Option<(u32, u32)>,
    /// The directories that are unfolded.
    pub(super) open: BTreeSet<String>,
    pub(super) chosen: Option<String>,
    /// The row of the tree that the keys act on, and what has them while they do.
    pub(super) cursor: Option<String>,
    pub(super) keys: FocusHandle,
    pub(super) scroll: UniformListScrollHandle,
    /// The file that was downloaded last, which can be opened.
    pub(super) downloaded: Option<PathBuf>,
    content: Content,
    /// Set while the list is read.
    listing: bool,
    /// Answers to older questions are dropped.
    listed_for: u64,
    read_for: u64,
}

impl HostView {
    pub(super) fn lists_files(&self) -> bool {
        self.tab == Tab::Files
    }

    pub(in crate::workbench) fn host(&self) -> &str {
        &self.remote.host
    }
}

/// What the host told about the chosen file.
enum Answer {
    Text(Option<Vec<u8>>),
    Patch(String),
}

/// The files, the changed ones, and what `git status` says.
type Found = (Vec<String>, Vec<ChangedFile>, Status);

pub(in crate::workbench) fn list_of(
    git: &Over,
    path: &Path,
    tab: Tab,
    scope: Scope,
) -> Result<Found, Error> {
    match tab {
        Tab::Files => {
            let arguments = [
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ];
            let found = git.run_lossy(path, &arguments)?;
            let names = found.split('\0').filter(|name| !name.is_empty());
            let mut names: Vec<String> = names.map(str::to_owned).collect();
            names.extend(files::empty_directories(git, path, &names)?);
            // git lists what it does not know yet before the rest, and a file in a conflict more than once.
            names.sort_unstable();
            names.dedup();
            names.truncate(PATHS);
            Ok((names, Vec::new(), Status::new()))
        }
        Tab::Changes => {
            let changed = changed_files_with(git, path, scope)?;
            let states = match scope {
                Scope::Uncommitted => status(git, path)?,
                _ => Status::new(),
            };
            Ok((Vec::new(), changed, states))
        }
    }
}

/// The files of a workspace of a host, as Quick Open lists them.
pub(in crate::workbench) fn host_files(git: &Over, path: &Path) -> Vec<String> {
    let found = list_of(git, path, Tab::Files, Scope::Uncommitted);
    found.map_or_else(
        |_| Vec::new(),
        |(files, ..)| files.into_iter().filter(|f| !f.ends_with('/')).collect(),
    )
}

impl Workbench {
    pub(in crate::workbench) fn open_host_view(
        &mut self,
        remote: Remote,
        path: PathBuf,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts.view = Some(HostView {
            remote,
            path,
            tab,
            scope: Scope::Uncommitted,
            files: Vec::new(),
            changed: Vec::new(),
            status: Status::new(),
            working: false,
            said: None,
            downloaded: None,
            naming: None,
            at: None,
            open: BTreeSet::new(),
            chosen: None,
            cursor: None,
            keys: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            content: Content::Nothing,
            listing: false,
            listed_for: 0,
            read_for: 0,
        });
        self.overlay = Some(Overlay::Host);
        self.keep_commit_message(window, cx);
        self.cleanup = None;
        self.focus_active(window, cx);
        self.read_host_list(window, cx);
    }

    /// The host and directory of the workspace in front, when it is on a host.
    pub(in crate::workbench) fn host_workspace(&self) -> Option<(String, PathBuf)> {
        match self.overlay {
            Some(Overlay::Host) => {
                let view = self.hosts.view.as_ref()?;
                Some((view.remote.host.clone(), view.path.clone()))
            }
            None => {
                let place = self.tab()?.host.as_ref()?;
                Some((place.host.clone(), place.directory.clone()?))
            }
            _ => None,
        }
    }

    /// Show a file of a workspace of a host, at a line and column when one is meant.
    pub(in crate::workbench) fn open_host_file(
        &mut self,
        (host, path): (String, PathBuf),
        file: String,
        at: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.remotes.iter().find(|r| r.host == host).cloned() else {
            return;
        };
        self.open_host_view(remote, path, Tab::Files, window, cx);
        if let Some(view) = &mut self.hosts.view {
            // The folders it is in are unfolded.
            let above = Path::new(&file).ancestors().skip(1);
            view.open
                .extend(above.filter_map(|p| p.to_str()).map(str::to_owned));
            view.chosen = Some(file);
            view.at = at;
        }
    }

    /// Keep a field for the message of a commit in the workspace that is shown.
    fn keep_commit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &self.hosts.view else {
            return;
        };
        let key = (view.remote.host.clone(), view.path.clone());
        self.hosts.messages.entry(key).or_insert_with(|| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 5)
                    .placeholder(tr("Message"))
            })
        });
    }

    /// Forget the view when what it shows matches `gone`.
    pub(in crate::workbench) fn close_host_view(&mut self, gone: impl Fn(&Remote, &Path) -> bool) {
        if (self.hosts.view.as_ref()).is_some_and(|v| gone(&v.remote, &v.path)) {
            self.hosts.view = None;
            if self.overlay == Some(Overlay::Host) {
                self.overlay = None;
            }
        }
    }

    /// Ask the host for the list again.
    pub(super) fn read_host_list(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        view.listed_for = ticket;
        view.read_for = ticket;
        view.listing = true;
        view.content = Content::Nothing;
        let (path, tab, scope) = (view.path.clone(), view.tab, view.scope);
        let host = view.remote.host.clone();
        cx.notify();
        let Some(git) = self.git_of(&host) else {
            self.host_list_read(
                ticket,
                Err(tr("ssh is not installed").to_owned()),
                window,
                cx,
            );
            return;
        };
        let reading = cx.background_spawn(async move {
            list_of(&git, &path, tab, scope).map_err(|error| clean(&error.to_string()))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.host_list_read(ticket, found, window, cx);
            });
        })
        .detach();
    }

    fn host_list_read(
        &mut self,
        ticket: u64,
        found: Result<Found, String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        if view.listed_for != ticket {
            return;
        }
        view.listing = false;
        cx.notify();
        match found {
            Ok((files, changed, states)) => {
                view.files = files;
                view.changed = changed;
                view.status = states;
            }
            Err(why) => {
                view.files.clear();
                view.changed.clear();
                view.content = Content::Failed(why.into());
                return;
            }
        }
        let chosen = view.chosen.clone().filter(|chosen| match view.tab {
            Tab::Files => view.files.contains(chosen),
            Tab::Changes => view.changed.iter().any(|file| &file.path == chosen),
        });
        // Changes are read at once, as those of this machine are; a file waits to be chosen.
        let chosen = chosen.or_else(|| view.changed.first().map(|file| file.path.clone()));
        view.chosen.clone_from(&chosen);
        if let Some(chosen) = chosen {
            self.read_host_file(chosen, window, cx);
        }
    }

    /// Ask the host for the file, or for its changes.
    fn read_host_file(&mut self, chosen: String, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let Some(host) = self.hosts.view.as_ref().map(|v| v.remote.host.clone()) else {
            return;
        };
        let Some(git) = self.git_of(&host) else {
            return;
        };
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        view.read_for = ticket;
        view.chosen = Some(chosen.clone());
        view.cursor = Some(chosen.clone());
        view.content = Content::Loading;
        let (path, scope) = (view.path.clone(), view.scope);
        let file = match view.tab {
            Tab::Files => None,
            Tab::Changes => view.changed.iter().find(|f| f.path == chosen).cloned(),
        };
        cx.notify();
        let encoded = self.editing.config.reading();
        let reading = cx.background_spawn(async move {
            let answer = match file {
                None => Answer::Text(git.content(&path.join(&chosen))?),
                Some(file) => {
                    let patches = file_patches_with(&git, &path, scope, &[file], true, encoded)?;
                    Answer::Patch(patches.concat())
                }
            };
            Ok::<_, Error>(answer)
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.host_file_read(ticket, answer, window, cx);
            });
        })
        .detach();
    }

    fn host_file_read(
        &mut self,
        ticket: u64,
        answer: Result<Answer, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side_by_side = self.side_by_side;
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        if view.read_for != ticket {
            return;
        }
        if let Ok(Answer::Text(Some(bytes))) = &answer {
            let Some(chosen) = view.chosen.clone() else {
                return;
            };
            let key = (view.remote.host.clone(), view.path.join(&chosen));
            let (files, path) = (view.tab == Tab::Files, view.path.clone());
            let at = view.at.take();
            let text = self.keep_draft_of_host(&key, bytes, window, cx);
            if text && files {
                self.editing.recent.visit(Some(&key.0), &path, &chosen);
            }
            if let Some(view) = &mut self.hosts.view {
                view.content = if text {
                    Content::Editor(key.clone())
                } else {
                    Content::Unshown
                };
            }
            if let (Some((line, column)), Some(draft)) = (at, self.hosts.drafts.get(&key)) {
                let at = Position::new(line.saturating_sub(1), column.saturating_sub(1));
                draft
                    .editor
                    .update(cx, |editor, cx| editor.set_cursor_position(at, window, cx));
            }
            cx.notify();
            return;
        }
        view.content = match answer {
            Ok(Answer::Text(_)) => Content::Unshown,
            Ok(Answer::Patch(patch)) if let Some(size) = orcxide_core::large_diff(&patch) => {
                Content::Large(size)
            }
            Ok(Answer::Patch(patch)) => {
                // A long patch is cut where it is, inside a part.
                let options = DiffParseOptions::new().truncated_hunks(true);
                match DiffFile::parse_with(&patch, options) {
                    Ok(files) => Content::Diff(cx.new(|cx| {
                        DiffState::new(files, cx)
                            .with_mode(crate::workbench::diff::view_mode(side_by_side))
                    })),
                    Err(error) => Content::Failed(clean(error.message()).into()),
                }
            }
            Err(error) => Content::Failed(clean(&error.to_string()).into()),
        };
        cx.notify();
    }

    pub(super) fn press_host_row(
        &mut self,
        path: String,
        directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        view.cursor = Some(path.clone());
        if view.tab == Tab::Files {
            view.keys.focus(window, cx);
        }
        if directory {
            if !view.open.remove(&path) {
                view.open.insert(path);
            }
            cx.notify();
        } else {
            self.read_host_file(path, window, cx);
        }
    }

    fn show_host_tab(&mut self, tab: Tab, scope: Scope, window: &Window, cx: &mut Context<Self>) {
        if let Some(view) = &mut self.hosts.view {
            if view.tab != tab {
                view.chosen = None;
            }
            view.tab = tab;
            view.scope = scope;
        }
        self.read_host_list(window, cx);
    }

    #[cfg(test)]
    pub(super) fn host_view_is_read(&self) -> bool {
        (self.hosts.view.as_ref())
            .is_some_and(|view| !view.listing && !matches!(view.content, Content::Loading))
    }

    /// What the view holds, for tests: the names in the list, and what is beside it.
    #[cfg(test)]
    pub(super) fn host_view_holds(&self, cx: &App) -> Option<(Vec<String>, String)> {
        let view = self.hosts.view.as_ref().filter(|view| !view.listing)?;
        let names = match view.tab {
            Tab::Files => view.files.clone(),
            Tab::Changes => view
                .changed
                .iter()
                .map(|f| format!("{} {}", f.status, f.path))
                .collect(),
        };
        let content = match &view.content {
            Content::Nothing => String::new(),
            Content::Loading => return None,
            Content::Editor(key) => {
                let draft = self.hosts.drafts.get(key)?;
                draft.editor.read(cx).value().to_string()
            }
            Content::Diff(diff) => format!("diff of {}", diff.read(cx).files().len()),
            Content::Unshown => "unshown".to_owned(),
            Content::Large(size) => format!("large diff of {} lines", size.modified),
            Content::Failed(why) => format!("failed: {why}"),
        };
        Some((names, content))
    }

    fn host_tab_button(
        id: &'static str,
        label: &'static str,
        chosen: bool,
        (tab, scope): (Tab, Scope),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        button(id, label, chosen, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_host_tab(tab, scope, window, cx);
            }))
    }

    /// The names at the left: the files as a tree, or those that were changed.
    fn host_list(view: &HostView, cx: &Context<Self>) -> AnyElement {
        let listed: Vec<(Row, Option<char>)> = match view.tab {
            Tab::Files => rows(&view.files, &view.open)
                .into_iter()
                .map(|row| (row, None))
                .collect(),
            Tab::Changes => (view.changed.iter())
                .map(|file| {
                    let row = Row {
                        depth: 0,
                        name: file.path.clone(),
                        path: file.path.clone(),
                        directory: false,
                        chain: Vec::new(),
                    };
                    (row, Some(file.status))
                })
                .collect(),
        };
        let files = view.tab == Tab::Files;
        let chosen = if files { &view.cursor } else { &view.chosen };
        let chosen = chosen.clone();
        let this = cx.weak_entity();
        let open = view.open.clone();
        let staged: BTreeSet<String> = (view.status.iter())
            .filter(|(_, state)| state.staged())
            .map(|(path, _)| path.clone())
            .collect();
        let field = view.naming.as_ref().map(|naming| naming.field(&listed));
        let added = usize::from(field.as_ref().is_some_and(|field| !field.replaces));
        uniform_list("host-list", listed.len() + added, move |range, _, cx| {
            range
                .map(|index| {
                    if let Some(field) = field.as_ref().filter(|field| field.index == index) {
                        return field.row(&this);
                    }
                    // The rows below the field of a new name stand one lower.
                    let index = match &field {
                        Some(field) if !field.replaces && index > field.index => index - 1,
                        _ => index,
                    };
                    let (row, status) = listed[index].clone();
                    let this = this.clone();
                    let mark = match (row.directory, open.contains(&row.path)) {
                        (false, _) => "",
                        (true, false) => "▸ ",
                        (true, true) => "▾ ",
                    };
                    let name = format!("{mark}{}", clean(&row.name));
                    let selected = chosen.as_ref() == Some(&row.path);
                    let indent = f32::from(u16::try_from(row.depth).unwrap_or(u16::MAX));
                    let offered = files.then(|| (this.clone(), row.path.clone(), row.directory));
                    let line = div()
                        .id(("host-file", index))
                        .debug_selector(move || format!("host-file-{index}"))
                        .flex()
                        .gap_2()
                        .pl(px(12.0_f32.mul_add(indent, 8.)))
                        .pr_2()
                        .cursor_pointer()
                        .when(selected, |row| row.bg(cx.theme().accent))
                        .children(status.map(|status| {
                            div()
                                .text_color(crate::look::git_color(status, cx))
                                .child(status.to_string())
                        }))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .children(staged.contains(&row.path).then(|| {
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr("Staged"))
                        }))
                        .on_click(move |_, window, cx| {
                            let (path, directory) = (row.path.clone(), row.directory);
                            let _ = this.update(cx, |this, cx| {
                                this.press_host_row(path, directory, window, cx);
                            });
                        });
                    match offered {
                        None => line.into_any_element(),
                        Some((this, path, directory)) => line
                            .context_menu(move |menu, _, _| {
                                files::menu(menu, &this, &path, directory)
                            })
                            .into_any_element(),
                    }
                })
                .collect()
        })
        .track_scroll(&view.scroll)
        .size_full()
        .into_any_element()
    }

    fn host_content(&self, view: &HostView, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let said = |text: SharedString| div().text_color(muted).child(text).into_any_element();
        match &view.content {
            Content::Nothing if view.listing => said(tr("Loading…").into()),
            Content::Nothing if view.tab == Tab::Changes => said(tr("No changes").into()),
            Content::Nothing => div().into_any_element(),
            Content::Loading => said(tr("Loading…").into()),
            Content::Unshown => said(tr("This file cannot be shown").into()),
            Content::Large(size) => crate::workbench::diff::large::fallback(
                view.chosen.as_deref().unwrap_or_default(),
                *size,
                cx,
            ),
            Content::Failed(why) => div()
                .text_color(cx.theme().danger)
                .child(why.clone())
                .into_any_element(),
            Content::Editor(key) => self.host_editor(key, cx),
            Content::Diff(diff) => {
                let font = self.font.family.clone();
                let diff = Diff::new(diff).size_full().when_some(font, |diff, font| {
                    diff.font_family(SharedString::from(font))
                });
                code_colored(diff, cx)
            }
        }
    }

    /// The editor of a file, with what saves it.
    fn host_editor(&self, key: &HostKey, cx: &Context<Self>) -> AnyElement {
        let Some(draft) = self.hosts.drafts.get(key) else {
            return div().into_any_element();
        };
        let unsaved = draft.unsaved(cx);
        let saved = key.clone();
        let save = button("host-save", tr("Save"), unsaved, cx)
            .debug_selector(|| "host-save".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.save_on_host(saved.clone(), Expected::Loaded, window, cx);
            }));
        let said = draft.said.clone();
        let pressed = key.clone();
        let font = self.font.family.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .key_context(file_view::CONTEXT)
            .on_action(cx.listener(move |this, _: &Save, window, cx| {
                this.save_on_host(pressed.clone(), Expected::Loaded, window, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(save)
                    .children(unsaved.then(|| div().child("\u{25cf}")))
                    .children(said)
                    .child(div().flex_1())
                    .child(Self::host_encoding_button(key, draft.encoding(), cx)),
            )
            .child(
                div().flex_1().min_h_0().child(code_colored(
                    Editor::new(&draft.editor)
                        .h(relative(1.0))
                        .when_some(font, |editor, font| {
                            editor.font_family(SharedString::from(font))
                        }),
                    cx,
                )),
            )
            .into_any_element()
    }

    pub(in crate::workbench) fn host_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(view) = &self.hosts.view else {
            return div().into_any_element();
        };
        let title = format!(
            "{} · {}",
            view.remote.host,
            clean(&view.path.display().to_string())
        );
        let (tab, scope) = (view.tab, view.scope);
        let tabs = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(Self::host_tab_button(
                "host-files",
                tr("Files"),
                tab == Tab::Files,
                (Tab::Files, scope),
                cx,
            ))
            .child(Self::host_tab_button(
                "host-changes",
                tr("Changes"),
                tab == Tab::Changes,
                (Tab::Changes, scope),
                cx,
            ));
        let key = (view.remote.host.clone(), view.path.clone());
        let uncommitted = tab == Tab::Changes && scope == Scope::Uncommitted;
        let buttons = (view.chosen.as_ref())
            .filter(|_| uncommitted)
            .and_then(|file| Some(Self::file_buttons(file, view.status.get(file)?, cx)));
        let commit = uncommitted.then(|| Self::commit_row(self.hosts.messages.get(&key), cx));
        let scopes = (tab == Tab::Changes).then(|| {
            div()
                .flex()
                .gap_2()
                .child(Self::host_tab_button(
                    "host-uncommitted",
                    tr("Uncommitted"),
                    scope == Scope::Uncommitted,
                    (Tab::Changes, Scope::Uncommitted),
                    cx,
                ))
                .child(Self::host_tab_button(
                    "host-branch",
                    tr("Branch"),
                    matches!(scope, Scope::Branch | Scope::Upstream),
                    (Tab::Changes, self.branch_scope()),
                    cx,
                ))
        });
        div()
            .id("host-view")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .text_sm()
            .child(tabs.child(Self::host_tab_button(
                "host-reload",
                tr("Reload"),
                false,
                (tab, scope),
                cx,
            )))
            .children(scopes)
            .children(view.said.clone())
            .children(view.downloaded.clone().map(|to| {
                button("host-open-downloaded", tr("Open"), false, cx)
                    .debug_selector(|| "host-open-downloaded".to_owned())
                    .on_click(move |_, _, cx| cx.open_with_system(&to))
            }))
            .children(buttons)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(240.))
                            .flex_none()
                            .h_full()
                            .child(Self::host_keys(view, cx).child(Self::host_list(view, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.host_content(view, cx)),
                    ),
            )
            .children(commit)
            .into_any_element()
    }
}
