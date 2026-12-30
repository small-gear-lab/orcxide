// The presets of sparse checkouts follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/sparse/SparseCheckoutPresetSelect.tsx
//   src/renderer/src/components/sparse/SparsePresetInlineEditor.tsx
//   src/renderer/src/components/sparse/SparseCheckoutPresetDraftForm.tsx
//   src/renderer/src/components/settings/repository/worktrees/SparsePresetSettingsSection.tsx
// and the choice of folders (commit ff0a65441):
//   src/renderer/src/components/sparse/SparseDirectoryPicker.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The presets of sparse checkouts: chosen for a new workspace, and made, edited and deleted there or in the
//! settings of the project.

use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{PresetProblem, Project, SparsePreset};

use super::Workbench;
use super::dialog::button;
use super::new_workspace::Work;
use super::sidebar::Field;
use super::ssh_hosts::HostChoices;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// The preset that is being made or edited.
pub(super) struct PresetForm {
    repository: PathBuf,
    /// The name it has; none is a new one.
    replaces: Option<String>,
    name: Entity<InputState>,
    directories: Entity<TextareaState>,
    problem: Option<SharedString>,
    /// The folders of the repository that are being chosen from.
    browse: Option<Browse>,
}

/// One folder of the repository, and the folders in it.
struct Browse {
    /// From the root, with no slash at either end; empty for the root.
    at: String,
    /// None while they are read.
    folders: Option<Result<Vec<String>, ()>>,
}

/// The folders that `git` follows in `at` of the repository.
fn folders(repository: &Path, at: &str) -> Result<Vec<String>, ()> {
    let tree = format!("HEAD:{at}");
    let listed = std::process::Command::new("git")
        .args(["ls-tree", "-d", "--name-only", "-z", &tree])
        .current_dir(repository)
        .output()
        .map_err(drop)?;
    if !listed.status.success() {
        return Err(());
    }
    Ok(String::from_utf8_lossy(&listed.stdout)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect())
}

fn said(problem: PresetProblem) -> String {
    match problem {
        PresetProblem::NameRequired => tr("Give the preset a name.").to_owned(),
        PresetProblem::NameTooLong => tr("The name is too long.").to_owned(),
        PresetProblem::NameExists(name) => trf("{} already exists", &[&name]),
        PresetProblem::NotInTheRepository => {
            tr("Use paths relative to the repository root.").to_owned()
        }
        PresetProblem::NoDirectory => tr("Add at least one directory.").to_owned(),
    }
}

/// A word to click.
fn link(id: impl Into<ElementId>, name: String, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || name)
        .px_1()
        .cursor_pointer()
        .child(label)
}

impl Workbench {
    pub(super) fn project_at(&self, repository: &Path) -> Option<&Project> {
        let mut projects = self.sidebar.projects.iter();
        projects.find(|p| p.repository.path == repository)
    }

    /// The dialog of a new workspace on a host, when `repository` is the one of it.
    fn on_host_dialog(&self, repository: &Path) -> Option<&HostChoices> {
        self.host_dialog_choices()
            .filter(|choices| choices.key == repository)
    }

    fn presets_of(&self, repository: &Path) -> &[SparsePreset] {
        if let Some(choices) = self.on_host_dialog(repository) {
            return &choices.presets;
        }
        let project = self.project_at(repository);
        project.map_or(&[], |p| &p.repository.settings.sparse_presets)
    }

    /// The preset chosen in the dialog of a new workspace.
    pub(super) fn chosen_preset(&self, work: &Work) -> Option<&SparsePreset> {
        let name = work.preset.as_ref()?;
        let field = self.sidebar.field.as_ref()?;
        let presets = self.presets_of(field.repository()?);
        presets.iter().find(|preset| &preset.name == name)
    }

    fn choose_preset(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.host_dialog_choices().is_some() {
            self.choose_host_preset(name);
            cx.notify();
            return;
        }
        let field = self.sidebar.field.as_mut();
        if let Some(work) = field.and_then(|field| field.work.as_mut()) {
            work.preset = name;
            cx.notify();
        }
    }

    fn edit_preset(
        &mut self,
        repository: PathBuf,
        preset: Option<SparsePreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (replaces, name, directories) = preset.map_or_default(|preset| {
            let directories = preset.directories.join("\n");
            (Some(preset.name.clone()), preset.name, directories)
        });
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("Web app and shared UI"))
                .default_value(name)
        });
        let directories = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .default_value(directories)
        });
        self.sidebar.preset = Some(PresetForm {
            repository,
            replaces,
            name,
            directories,
            problem: None,
            browse: None,
        });
        cx.notify();
    }

    /// List the folders of `at`, to add one of them to the preset.
    fn browse_folders(&mut self, at: String, window: &Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.sidebar.preset else {
            return;
        };
        form.browse = Some(Browse {
            at: at.clone(),
            folders: None,
        });
        let repository = form.repository.clone();
        let of = at.clone();
        let reading = cx.background_spawn(async move { folders(&repository, &of) });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                let browse = this.sidebar.preset.as_mut().and_then(|f| f.browse.as_mut());
                if let Some(browse) = browse.filter(|browse| browse.at == at) {
                    browse.folders = Some(read);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn add_folder(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.sidebar.preset else {
            return;
        };
        form.browse = None;
        let field = form.directories.clone();
        let typed = field.read(cx).value().to_string();
        let typed = typed.trim_end();
        let lines = if typed.is_empty() {
            path.to_owned()
        } else {
            format!("{typed}\n{path}")
        };
        field.update(cx, |input, cx| input.set_value(lines, window, cx));
        cx.notify();
    }

    /// "Add a folder", and the folders of the repository while one is chosen.
    fn folder_picker(&self, form: &PresetForm, cx: &Context<Self>) -> Option<Div> {
        // The folders of a repository on a host are not read from here.
        if self.on_host_dialog(&form.repository).is_some() {
            return None;
        }
        let open = button(
            "preset-browse",
            tr("Add a folder"),
            form.browse.is_some(),
            cx,
        )
        .debug_selector(|| "preset-browse".to_owned())
        .on_click(cx.listener(|this, _, window, cx| {
            match &mut this.sidebar.preset {
                Some(form) if form.browse.is_some() => form.browse = None,
                Some(_) => return this.browse_folders(String::new(), window, cx),
                None => {}
            }
            cx.notify();
        }));
        let picker = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().child(open));
        let Some(browse) = &form.browse else {
            return Some(picker);
        };
        let muted = cx.theme().muted_foreground;
        let step = |id: usize, label: String, to: String| {
            link(("preset-trail", id), format!("preset-trail-{id}"), "")
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.browse_folders(to.clone(), window, cx);
                }))
        };
        let parts: Vec<&str> = browse.at.split('/').filter(|p| !p.is_empty()).collect();
        let trail = std::iter::once(step(0, tr("Repository root").to_owned(), String::new()))
            .chain(
                (0..parts.len())
                    .map(|at| step(at + 1, format!("› {}", parts[at]), parts[..=at].join("/"))),
            );
        let typed = form.directories.read(cx).value().to_string();
        let said = match &browse.folders {
            None => Some(tr("Reading folders…")),
            Some(Err(())) => Some(tr("Could not read this folder. Type the path instead.")),
            Some(Ok(folders)) => folders.is_empty().then(|| tr("No folders found.")),
        };
        let rows = browse.folders.iter().flatten().flatten().enumerate();
        let rows: Vec<_> = rows
            .map(|(index, name)| {
                let path = if browse.at.is_empty() {
                    name.clone()
                } else {
                    format!("{}/{name}", browse.at)
                };
                let added = typed.lines().any(|line| line.trim() == path);
                let (chosen, opened) = (path.clone(), path);
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(("preset-folder", index))
                            .debug_selector(move || format!("preset-folder-{index}"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name.clone())
                            .when(!added, |row| {
                                row.cursor_pointer().on_click(cx.listener(
                                    move |this, _, window, cx| this.add_folder(&chosen, window, cx),
                                ))
                            }),
                    )
                    .children(added.then(|| div().text_color(muted).child(tr("Added"))))
                    .child(
                        link(("preset-open", index), format!("preset-open-{index}"), "›").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.browse_folders(opened.clone(), window, cx);
                            }),
                        ),
                    )
            })
            .collect();
        Some(
            picker
                .child(div().flex().flex_wrap().text_color(muted).children(trail))
                .children(said.map(|said| div().text_color(muted).child(said)))
                .child(
                    div()
                        .id("preset-folders")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
        )
    }

    /// Save what `change` makes of the presets of a project.
    fn store_presets(
        &mut self,
        repository: &Path,
        change: impl FnOnce(&mut Vec<SparsePreset>),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.on_host_dialog(repository).is_some() {
            self.store_host_presets(change);
            cx.notify();
            return;
        }
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let mut settings = project.repository.settings.clone();
        change(&mut settings.sparse_presets);
        let change = Change::Configure {
            repository: repository.to_owned(),
            name: project.repository.name.clone(),
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    #[cfg(test)]
    pub(super) fn fill_preset(
        &self,
        name: &str,
        directories: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &self.sidebar.preset {
            let (name, directories) = (name.to_owned(), directories.to_owned());
            form.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
            form.directories
                .update(cx, |input, cx| input.set_value(directories, window, cx));
        }
    }

    #[cfg(test)]
    pub(super) fn type_workspace_name(
        &self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(field) = &self.sidebar.field {
            let name = name.to_owned();
            field
                .input
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    fn save_preset(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(mut form) = self.sidebar.preset.take() else {
            return;
        };
        let typed = SparsePreset::typed(
            &form.name.read(cx).value(),
            &form.directories.read(cx).value(),
            self.presets_of(&form.repository),
            form.replaces.as_deref(),
        );
        match typed {
            Ok(preset) => {
                self.choose_preset(Some(preset.name.clone()), cx);
                let replaces = form.replaces;
                self.store_presets(
                    &form.repository,
                    |presets| {
                        let at = presets
                            .iter()
                            .position(|p| Some(&p.name) == replaces.as_ref());
                        match at {
                            Some(at) => presets[at] = preset,
                            None => presets.push(preset),
                        }
                    },
                    window,
                    cx,
                );
            }
            Err(problem) => {
                form.problem = Some(said(problem).into());
                self.sidebar.preset = Some(form);
            }
        }
        cx.notify();
    }

    fn delete_preset(
        &mut self,
        repository: &Path,
        name: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.preset = None;
        self.store_presets(
            repository,
            |presets| presets.retain(|preset| preset.name != name),
            window,
            cx,
        );
        cx.notify();
    }

    fn preset_editor(&self, repository: &Path, cx: &Context<Self>) -> Option<Div> {
        let form = self.sidebar.preset.as_ref()?;
        if form.repository != repository {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let title = if form.replaces.is_some() {
            tr("Edit sparse preset")
        } else {
            tr("New sparse preset")
        };
        let delete = form.replaces.clone().map(|name| {
            let repository = form.repository.clone();
            link("preset-delete", "preset-delete".to_owned(), tr("Delete"))
                .mr_auto()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.delete_preset(&repository, &name, window, cx);
                }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(tr("Name"))
                .child(Input::new(&form.name))
                .child(tr("Directories"))
                .child(
                    div()
                        .text_color(muted)
                        .child(tr("One repo-relative path on each line.")),
                )
                .children(self.folder_picker(form, cx))
                .child(Textarea::new(&form.directories))
                .child(div().text_color(muted).child(tr(
                    "Git also keeps files at the repository root and along the parent folders of these directories.",
                )))
                .children(
                    form.problem
                        .clone()
                        .map(|said| div().text_color(cx.theme().danger).child(said)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .children(delete)
                        .child(
                            button("preset-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.sidebar.preset = None;
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            button("preset-save", tr("Save preset"), true, cx)
                                .debug_selector(|| "preset-save".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_preset(window, cx);
                                })),
                        ),
                ),
        )
    }

    /// The choice of the dialog of a new workspace, and the preset that is edited there.
    pub(super) fn preset_choice(&self, field: &Field, cx: &Context<Self>) -> Option<Div> {
        let work = field.work.as_ref().filter(|work| !work.folder)?;
        let repository = field.repository()?.to_owned();
        let chosen = self.chosen_preset(work).cloned();
        Some(self.preset_row(&repository, chosen.as_ref(), cx))
    }

    /// The presets of `repository` to choose from, with `chosen` marked.
    pub(super) fn preset_row(
        &self,
        repository: &Path,
        chosen: Option<&SparsePreset>,
        cx: &Context<Self>,
    ) -> Div {
        let choice = |at: usize, label: String, name: Option<String>| {
            let selected = chosen.map(|p| &p.name) == name.as_ref();
            div()
                .id(("preset", at))
                .debug_selector(move || format!("preset-{at}"))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .when(selected, |choice| choice.bg(cx.theme().accent))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_preset(name.clone(), cx)))
        };
        let presets = self.presets_of(repository).iter().enumerate();
        let choices: Vec<_> = presets
            .map(|(at, preset)| choice(at + 1, preset.name.clone(), Some(preset.name.clone())))
            .collect();
        let full = choice(0, tr("Full checkout").to_owned(), None);
        let (new, edited) = (repository.to_owned(), repository.to_owned());
        let new = link("preset-new", "preset-new".to_owned(), tr("New preset")).on_click(
            cx.listener(move |this, _, window, cx| {
                this.edit_preset(new.clone(), None, window, cx);
            }),
        );
        let edit = chosen.cloned().map(|preset| {
            link("preset-edit", "preset-edit".to_owned(), tr("Edit")).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.edit_preset(edited.clone(), Some(preset.clone()), window, cx);
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Sparse checkout")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(full)
                    .children(choices)
                    .child(new)
                    .children(edit),
            )
            .children(self.preset_editor(repository, cx))
    }

    /// The presets in the settings of a project.
    pub(super) fn preset_settings(&self, project: &Project, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let repository = &project.repository.path;
        let presets = &project.repository.settings.sparse_presets;
        let rows = presets.iter().enumerate().map(|(at, preset)| {
            let (edited, removed) = (repository.clone(), repository.clone());
            let (shown, name) = (preset.clone(), preset.name.clone());
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div().flex_1().min_w_0().child(preset.name.clone()).child(
                        div()
                            .truncate()
                            .text_color(muted)
                            .child(preset.directories.join(", ")),
                    ),
                )
                .child(
                    link(
                        ("preset-row-edit", at),
                        format!("preset-row-edit-{at}"),
                        tr("Edit"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_preset(edited.clone(), Some(shown.clone()), window, cx);
                    })),
                )
                .child(
                    link(
                        ("preset-row-delete", at),
                        format!("preset-row-delete-{at}"),
                        tr("Delete"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.delete_preset(&removed, &name, window, cx);
                    })),
                )
        });
        let none = presets.is_empty().then(|| {
            div()
                .text_color(muted)
                .child(tr("No sparse presets saved for this repository."))
        });
        let new = repository.clone();
        let add = button("preset-add", tr("New preset"), false, cx)
            .debug_selector(|| "preset-add".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.edit_preset(new.clone(), None, window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Sparse checkout presets")),
                    )
                    .child(div().text_color(muted).child(tr(
                        "Manage saved directory sets for sparse worktree creation.",
                    ))),
            )
            .children(none)
            .children(rows)
            .child(div().flex().child(add))
            .children(self.preset_editor(repository, cx))
    }
}
