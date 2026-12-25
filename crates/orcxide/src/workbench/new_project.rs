//! A project that is added: a folder that is there, a clone of a URL, or a new repository.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{clone_repository_asking, create_repository};

use super::Workbench;
use super::sidebar::{Field, expanded};
use crate::backend::Change;
use crate::i18n::tr;

/// Where new repositories are put unless another place is chosen; beside the worktrees.
const PARENT: &str = "~/orcxide/projects";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Folder,
    Clone,
    Create,
}

/// The fields of a project besides the one of the dialog, which takes the path, the URL or the name.
pub(super) struct NewProject {
    pub(super) kind: Kind,
    /// The directory a clone or a new repository is made in.
    pub(super) parent: Entity<InputState>,
    /// The name of the directory of a clone, when not the one of the URL.
    folder: Entity<InputState>,
    /// Set to stop a clone, or the look for the repositories under a folder.
    pub(super) stop: Arc<AtomicBool>,
    _events: [Subscription; 2],
}

/// A dialog that is put away stops what it started.
impl Drop for NewProject {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Workbench {
    /// Add the choice of the kind of project to the dialog that adds one.
    pub(super) fn ask_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("Folder to put it in"))
                .default_value(PARENT)
        });
        let folder = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("Folder name (default: from the URL)"))
        });
        let parent_events =
            cx.subscribe_in(
                &parent,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::Change => {
                        this.project_changed(cx);
                        if input.read(cx).focus_handle(cx).is_focused(window) {
                            this.complete_in(input, cx);
                        }
                    }
                    InputEvent::PressEnter { .. } => this.project_return(window, cx),
                    InputEvent::Focus | InputEvent::Blur => {}
                },
            );
        let folder_events =
            cx.subscribe_in(&folder, window, |this, _, event, window, cx| match event {
                InputEvent::Focus => this.offer_no_directory(cx),
                InputEvent::Change => this.project_changed(cx),
                InputEvent::PressEnter { .. } => this.project_return(window, cx),
                InputEvent::Blur => {}
            });
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        // The offered directories are those of the field that is typed in.
        cx.subscribe(&field.input, |this, _, event, cx| {
            let by_name = this
                .sidebar
                .field
                .as_ref()
                .and_then(|field| field.project.as_ref())
                .is_some_and(|project| project.kind != Kind::Folder);
            if matches!(event, InputEvent::Focus) && by_name {
                this.offer_no_directory(cx);
            }
        })
        .detach();
        field.project = Some(NewProject {
            kind: Kind::Folder,
            parent,
            folder,
            stop: Arc::default(),
            _events: [parent_events, folder_events],
        });
    }

    fn offer_no_directory(&mut self, cx: &mut Context<Self>) {
        if let Some(field) = &mut self.sidebar.field {
            field.completions.clear();
            field.chosen = None;
            cx.notify();
        }
    }

    /// What went wrong was about what had been typed before.
    fn project_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(field) = &mut self.sidebar.field {
            field.error = None;
            cx.notify();
        }
    }

    fn project_return(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.sidebar.field.as_ref().and_then(|field| field.chosen) {
            Some(chosen) => self.take_completion(chosen, window, cx),
            None => self.confirm_field(window, cx),
        }
    }

    pub(super) fn choose_project_kind(
        &mut self,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        if field.waiting {
            return;
        }
        let Some(project) = &mut field.project else {
            return;
        };
        project.kind = kind;
        field.error = None;
        field.completions.clear();
        field.chosen = None;
        let hint = match kind {
            Kind::Folder => tr("Path of a repository or a folder"),
            Kind::Clone => tr("URL of the repository"),
            Kind::Create => tr("Name of the repository"),
        };
        field.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_placeholder(hint, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Put the folder that the desktop gave where the dialog takes one.
    pub(super) fn folder_picked(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.sidebar.field.as_ref().and_then(|f| f.project.as_ref());
        match project {
            Some(project) if project.kind != Kind::Folder => {
                let shown = path.to_string_lossy().into_owned();
                project
                    .parent
                    .update(cx, |input, cx| input.set_value(shown, window, cx));
                self.project_changed(cx);
            }
            _ => self.add_repository(path, window, cx),
        }
    }

    /// Clone or create the repository of the dialog, and add it. The dialog stays until that is done, and keeps what
    /// was typed when it fails.
    pub(super) fn make_project(&mut self, answer: String, window: &Window, cx: &mut Context<Self>) {
        let Some(field) = &mut self.sidebar.field else {
            return;
        };
        let Some(project) = &mut field.project else {
            return;
        };
        let typed = project.parent.read(cx).value().trim().to_owned();
        if typed.is_empty() {
            return;
        }
        let parent = expanded(&typed);
        let folder = project.folder.read(cx).value().trim().to_owned();
        let kind = project.kind;
        project.stop = Arc::default();
        let stop = project.stop.clone();
        field.waiting = true;
        field.error = None;
        field.completions.clear();
        field.chosen = None;
        let asking = field.input.clone();
        cx.notify();

        // What `ssh` asks for a URL is asked in the window.
        let attempt = self.next_id();
        let ask = (self.hosts.links.keeping.as_ref())
            .map_or_else(Vec::new, |keeping| keeping.askpass.environment(attempt));
        let making = cx.background_spawn(async move {
            match kind {
                Kind::Clone => {
                    clone_repository_asking(&answer, &parent, Some(&folder), &stop, &ask)
                }
                _ => create_repository(&parent, &answer),
            }
            .map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = making.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // It may have been put away meanwhile.
                let Some(field) = this
                    .sidebar
                    .field
                    .as_mut()
                    .filter(|field| field.input == asking)
                else {
                    return;
                };
                field.waiting = false;
                match made {
                    Ok(path) => this.submit(Change::Add(path), window, cx),
                    Err(problem) => field.error = Some(problem.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the button that confirms says, and what it says while that is done.
    pub(super) fn project_words(field: &Field) -> (&'static str, &'static str) {
        match field.project.as_ref().map(|project| project.kind) {
            Some(Kind::Clone) => (tr("Clone"), tr("Cloning…")),
            Some(Kind::Create) => (tr("Create"), tr("Working…")),
            _ => (tr("Add"), tr("Working…")),
        }
    }

    pub(super) fn project_kinds(project: &NewProject, cx: &Context<Self>) -> Div {
        let kinds = [
            (Kind::Folder, tr("Open a folder")),
            (Kind::Clone, tr("Clone from a URL")),
            (Kind::Create, tr("Create a repository")),
        ];
        let chosen = project.kind;
        let choices = kinds.into_iter().enumerate().map(|(index, (kind, label))| {
            div()
                .id(("project-kind", index))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .when(chosen == kind, |choice| {
                    choice
                        .bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_project_kind(kind, window, cx);
                }))
        });
        div().flex().flex_wrap().gap_1().children(choices)
    }

    /// Where a clone or a new repository goes.
    pub(super) fn project_fields(project: &NewProject) -> Option<Div> {
        (project.kind != Kind::Folder).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(Input::new(&project.parent))
                .children((project.kind == Kind::Clone).then(|| Input::new(&project.folder)))
        })
    }
}
