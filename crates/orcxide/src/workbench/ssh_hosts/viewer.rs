//! The files and the changes of a workspace on a host, to be read. Nothing here writes to the host.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::diff::{Diff, DiffFile, DiffParseOptions, DiffState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, Error, Git, Scope, changed_files_with, file_patches_with};

use super::Workbench;
use crate::i18n::tr;
use crate::remotes::{Over, Remote, clean};
use crate::workbench::Overlay;
use crate::workbench::dialog::button;
use crate::workbench::explorer::{Row, rows};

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
    /// The lines of a file.
    Text(Vec<SharedString>),
    Diff(Entity<DiffState>),
    /// Not text, too large, or a link.
    Unshown,
    Failed(SharedString),
}

pub(in crate::workbench) struct HostView {
    remote: Remote,
    path: PathBuf,
    tab: Tab,
    scope: Scope,
    files: Vec<String>,
    changed: Vec<ChangedFile>,
    /// The directories that are unfolded.
    open: BTreeSet<String>,
    chosen: Option<String>,
    content: Content,
    /// Set while the list is read.
    listing: bool,
    /// Answers to older questions are dropped.
    listed_for: u64,
    read_for: u64,
}

impl HostView {
    pub(in crate::workbench) fn host(&self) -> &str {
        &self.remote.host
    }
}

/// What the host told about the chosen file.
enum Answer {
    Text(Option<String>),
    Patch(String),
}

fn list_of(
    git: &Over,
    path: &Path,
    tab: Tab,
    scope: Scope,
) -> Result<(Vec<String>, Vec<ChangedFile>), Error> {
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
            // git lists what it does not know yet before the rest, and a file in a conflict more than once.
            names.sort_unstable();
            names.dedup();
            names.truncate(PATHS);
            Ok((names, Vec::new()))
        }
        Tab::Changes => Ok((Vec::new(), changed_files_with(git, path, scope)?)),
    }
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
            open: BTreeSet::new(),
            chosen: None,
            content: Content::Nothing,
            listing: false,
            listed_for: 0,
            read_for: 0,
        });
        self.overlay = Some(Overlay::Host);
        self.cleanup = None;
        self.focus_active(window, cx);
        self.read_host_list(window, cx);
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
    fn read_host_list(&mut self, window: &Window, cx: &mut Context<Self>) {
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
        found: Result<(Vec<String>, Vec<ChangedFile>), String>,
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
            Ok((files, changed)) => {
                view.files = files;
                view.changed = changed;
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
        view.content = Content::Loading;
        let (path, scope) = (view.path.clone(), view.scope);
        let file = match view.tab {
            Tab::Files => None,
            Tab::Changes => view.changed.iter().find(|f| f.path == chosen).cloned(),
        };
        cx.notify();
        let reading = cx.background_spawn(async move {
            let answer = match file {
                None => Answer::Text(git.text(&path.join(&chosen))?),
                Some(file) => {
                    let patches = file_patches_with(&git, &path, scope, &[file])?;
                    Answer::Patch(patches.concat())
                }
            };
            Ok::<_, Error>(answer)
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = reading.await;
            let _ = this.update(cx, |this, cx| this.host_file_read(ticket, answer, cx));
        })
        .detach();
    }

    fn host_file_read(
        &mut self,
        ticket: u64,
        answer: Result<Answer, Error>,
        cx: &mut Context<Self>,
    ) {
        let side_by_side = self.side_by_side;
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        if view.read_for != ticket {
            return;
        }
        view.content = match answer {
            Ok(Answer::Text(Some(text))) => {
                Content::Text(text.lines().map(|line| clean(line).into()).collect())
            }
            Ok(Answer::Text(None)) => Content::Unshown,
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

    fn press_host_row(
        &mut self,
        path: String,
        directory: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = &mut self.hosts.view else {
            return;
        };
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
            Content::Text(lines) => lines.join("\n"),
            Content::Diff(diff) => format!("diff of {}", diff.read(cx).files().len()),
            Content::Unshown => "unshown".to_owned(),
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
                    };
                    (row, Some(file.status))
                })
                .collect(),
        };
        let chosen = view.chosen.clone();
        let this = cx.weak_entity();
        let open = view.open.clone();
        uniform_list("host-list", listed.len(), move |range, _, cx| {
            range
                .map(|index| {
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
                    div()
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
                        .child(div().truncate().child(name))
                        .on_click(move |_, window, cx| {
                            let (path, directory) = (row.path.clone(), row.directory);
                            let _ = this.update(cx, |this, cx| {
                                this.press_host_row(path, directory, window, cx);
                            });
                        })
                })
                .collect()
        })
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
            Content::Failed(why) => div()
                .text_color(cx.theme().danger)
                .child(why.clone())
                .into_any_element(),
            Content::Text(lines) => {
                let lines = lines.clone();
                let font = self.font.family.clone();
                uniform_list("host-text", lines.len(), move |range, _, _| {
                    range
                        .map(|index| {
                            div()
                                .flex()
                                .gap_2()
                                .whitespace_nowrap()
                                .child(
                                    div()
                                        .w_12()
                                        .text_color(muted)
                                        .child((index + 1).to_string()),
                                )
                                .child(lines[index].clone())
                        })
                        .collect()
                })
                .size_full()
                .when_some(font, |list, font| {
                    list.font_family(SharedString::from(font))
                })
                .into_any_element()
            }
            Content::Diff(diff) => {
                let font = self.font.family.clone();
                Diff::new(diff)
                    .size_full()
                    .when_some(font, |diff, font| {
                        diff.font_family(SharedString::from(font))
                    })
                    .into_any_element()
            }
        }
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
                    scope == Scope::Branch,
                    (Tab::Changes, Scope::Branch),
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
                            .child(Self::host_list(view, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.host_content(view, cx)),
                    ),
            )
            .into_any_element()
    }
}
