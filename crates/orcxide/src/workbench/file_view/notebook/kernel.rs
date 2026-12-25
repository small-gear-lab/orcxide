// The queue of the cells, the start of the kernel, the offer to install ipykernel or to make a `.venv`, and what is
// said when a kernel does not start or dies follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/notebook/kernel/useIpynbCellExecution.ts
//   src/renderer/src/components/editor/notebook/kernel/ipynb-kernel-session.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The kernel of the notebook of a tab. It ends with the tab. Nothing of a notebook runs before the user asked for
//! a cell and said that the notebook is trusted.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use gpui_kit::*;
use orcxide_core::notebook::{
    CellKind, Environment, Environments, Frame, Kernel, LiveOutputs, Notebook, create_venv,
    describe_python, install_ipykernel, python_environments, venv_parent,
};

use super::NotebookView;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};

/// How long after an interrupt a cell that still runs is said not to answer.
const STALLED: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    Off,
    Starting,
    Ready,
    Dead,
}

struct Queued {
    key: String,
    code: String,
}

pub(super) struct Running {
    pub(super) key: String,
    pub(super) live: LiveOutputs,
    started: Instant,
}

/// Getting ipykernel into a Python; while this is there, its panel is shown and the cells wait.
pub(super) struct Setup {
    pub(super) base: Environment,
    /// Make a `.venv`, as pip refuses to install into this Python or the user asked for one.
    pub(super) venv: bool,
    pub(super) working: bool,
    pub(super) error: Option<String>,
}

pub(super) enum Picker {
    Looking,
    Found(Environments),
}

#[derive(Default)]
pub(in crate::workbench) struct Session {
    pub(super) trusted: bool,
    pub(super) status: Status,
    queue: VecDeque<Queued>,
    pub(super) running: Option<Running>,
    pub(super) setup: Option<Setup>,
    pub(super) environment: Option<Environment>,
    /// The list of Pythons, while it is open.
    pub(super) picker: Option<Picker>,
    kernel: Option<(Kernel, Receiver<Frame>)>,
    /// Tells a start apart from one before it.
    start: u64,
    interrupted: Option<Instant>,
    /// How long the run of a cell took.
    pub(super) took: HashMap<String, Duration>,
}

impl Session {
    pub(super) fn queued(&self, key: &str) -> bool {
        self.queue.iter().any(|queued| queued.key == key)
    }

    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || !self.queue.is_empty()
    }

    pub(super) fn stalled(&self) -> bool {
        self.running.is_some() && self.interrupted.is_some_and(|at| at.elapsed() > STALLED)
    }
}

impl Workbench {
    fn session(&mut self, id: Id) -> Option<&mut Session> {
        let file = self.files.iter_mut().find(|file| file.id == id)?;
        file.notebook.as_mut().map(|view| &mut view.session)
    }

    /// The notebook of a tab, its path and the root of its workspace.
    fn notebook_of(&self, id: Id) -> Option<(&NotebookView, PathBuf, Option<PathBuf>)> {
        let file = self.files.iter().find(|file| file.id == id)?;
        let view = file.notebook.as_deref()?;
        Some((view, file.path.clone(), file.workspace.clone()))
    }

    /// Run these cells; asks first whether the notebook is trusted.
    pub(super) fn run_cells(
        &mut self,
        id: Id,
        keys: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_notebook(id, window, cx);
        let Some(book) = self.notebook_of(id).and_then(|(view, ..)| view.book()) else {
            return;
        };
        if book.language != "python" {
            self.say_of(id, tr("Only Python notebooks can run in orcxide."), cx);
            return;
        }
        let places: Vec<usize> = keys
            .iter()
            .filter_map(|key| book.position(key))
            .filter(|&at| book.cells[at].kind == CellKind::Code)
            .collect();
        if places.is_empty() {
            return;
        }
        // Without an id a cell is told apart by its place, and a move would take the outputs elsewhere.
        self.change_notebook(id, Notebook::with_ids, window, cx);
        let Some(book) = self.notebook_of(id).and_then(|(view, ..)| view.book()) else {
            return;
        };
        let cells: Vec<(String, String)> = places
            .into_iter()
            .map(|at| (book.key(at), book.cells[at].source.clone()))
            .collect();
        if self.session(id).is_some_and(|session| session.trusted) {
            self.enqueue(id, cells, window, cx);
            return;
        }
        let run = Choice::new("run-cell", "Run cell", false, move |this, window, cx| {
            if let Some(session) = this.session(id) {
                session.trusted = true;
            }
            this.enqueue(id, cells.clone(), window, cx);
        });
        let lines = vec![Line::Text(
            tr(
                "Notebook cells execute local Python on this machine from the notebook folder. Only run cells from files you trust.",
            )
            .to_owned(),
        )];
        let title = tr("Run Notebook Code?").to_owned();
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![run], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn say_of(&mut self, id: Id, said: &str, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.said = Some(said.to_owned().into());
            cx.notify();
        }
    }

    fn enqueue(
        &mut self,
        id: Id,
        cells: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session(id) else {
            return;
        };
        for (key, code) in cells {
            let there =
                session.queued(&key) || session.running.as_ref().is_some_and(|run| run.key == key);
            if !there {
                session.queue.push_back(Queued { key, code });
            }
        }
        cx.notify();
        match session.status {
            Status::Ready => Self::pump(session),
            Status::Off | Status::Dead if session.setup.is_none() => {
                self.start_kernel(id, window, cx);
            }
            Status::Off | Status::Dead | Status::Starting => {}
        }
    }

    /// Give the kernel the next cell, when it runs none.
    fn pump(session: &mut Session) {
        if session.status != Status::Ready || session.running.is_some() {
            return;
        }
        let Some((kernel, _)) = &mut session.kernel else {
            return;
        };
        if let Some(next) = session.queue.pop_front() {
            kernel.execute(&next.code);
            session.interrupted = None;
            session.running = Some(Running {
                key: next.key,
                live: LiveOutputs::default(),
                started: Instant::now(),
            });
        }
    }

    /// Start a kernel in the chosen Python, or in the nearest one.
    pub(super) fn start_kernel(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.next_id();
        let Some((_, path, root)) = self.notebook_of(id) else {
            return;
        };
        let Some(session) = self.session(id).filter(|session| session.trusted) else {
            return;
        };
        session.status = Status::Starting;
        session.kernel = None;
        session.start = start;
        cx.notify();
        if let Some(chosen) = session.environment.clone() {
            self.launch(id, &chosen, window, cx);
            return;
        }
        let found = cx.background_spawn(async move {
            let found = python_environments(&path, root.as_deref(), true);
            found.workspace.into_iter().chain(found.path).next()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.session(id).is_none_or(|session| session.start != start) {
                    return;
                }
                let Some(found) = found else {
                    this.fail_queue(
                        id,
                        tr("Python was not found on this computer. Install it from python.org, then run the cell again."),
                        "",
                        window,
                        cx,
                    );
                    return;
                };
                if let Some(session) = this.session(id) {
                    session.environment = Some(found.clone());
                }
                this.launch(id, &found, window, cx);
            });
        })
        .detach();
    }

    fn launch(
        &mut self,
        id: Id,
        python: &Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, path, _)) = self.notebook_of(id) else {
            return;
        };
        // Its own folder, so that relative imports and paths of data work.
        let path = path.canonicalize().unwrap_or(path);
        let folder = path.parent().map_or_default(PathBuf::from);
        let started = Kernel::start(&python.path, &folder);
        let Some(session) = self.session(id) else {
            return;
        };
        let start = session.start;
        match started {
            Ok(started) => session.kernel = Some(started),
            Err(error) => {
                let why = error.to_string();
                self.fail_queue(id, tr("The kernel failed to start."), &why, window, cx);
                return;
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let more = this.update_in(cx, |this, window, cx| {
                    this.read_kernel(id, start, window, cx)
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Take what the kernel said, and say whether to look again.
    fn read_kernel(
        &mut self,
        id: Id,
        start: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        loop {
            let Some(session) = self.session(id).filter(|session| session.start == start) else {
                return false;
            };
            let Some((_, frames)) = &session.kernel else {
                return false;
            };
            let Ok(frame) = frames.try_recv() else {
                if session.stalled() {
                    cx.notify();
                }
                return true;
            };
            self.take_frame(id, frame, window, cx);
            cx.notify();
        }
    }

    fn take_frame(&mut self, id: Id, frame: Frame, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        match frame {
            Frame::Ready => {
                session.status = Status::Ready;
                session.setup = None;
                Self::pump(session);
            }
            Frame::Output { of, content } => {
                if let Some(running) = &mut session.running {
                    running.live.apply(&of, &content);
                }
            }
            Frame::Done { ok, count } => {
                // As in Jupyter, an error or an interrupt drops the cells that wait.
                if !ok {
                    session.queue.clear();
                }
                self.keep_run(id, count, window, cx);
                if let Some(session) = self.session(id) {
                    Self::pump(session);
                }
            }
            Frame::MissingIpykernel { externally_managed } => {
                session.status = Status::Off;
                session.kernel = None;
                session.setup = session.environment.clone().map(|base| Setup {
                    base,
                    venv: externally_managed,
                    working: false,
                    error: None,
                });
            }
            Frame::Failed(why) => {
                self.fail_queue(id, tr("The kernel failed to start."), &why, window, cx);
            }
            Frame::Exit(why) => {
                session.queue.clear();
                session.status = Status::Dead;
                session.kernel = None;
                if let Some(running) = &mut session.running {
                    let said = format!("{}\n{why}", tr("The kernel died."));
                    running.live.outputs.push(LiveOutputs::notice(&said));
                }
                self.keep_run(id, None, window, cx);
            }
        }
    }

    /// Write what the running cell printed into the notebook.
    fn keep_run(
        &mut self,
        id: Id,
        count: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session(id) else {
            return;
        };
        let Some(run) = session.running.take() else {
            return;
        };
        if count.is_some() {
            session.took.insert(run.key.clone(), run.started.elapsed());
        }
        self.sync_notebook(id, window, cx);
        let kept = self
            .notebook_of(id)
            .and_then(|(view, ..)| view.book())
            .is_some_and(|book| book.position(&run.key).is_some());
        if !kept {
            self.say_of(
                id,
                tr("The cell of a run is gone, so its output was not kept"),
                cx,
            );
            return;
        }
        let outputs = run.live.outputs;
        self.change_notebook(
            id,
            |book| {
                book.position(&run.key).map_or_else(
                    || book.text().to_owned(),
                    |at| book.set_run(at, &outputs, count),
                )
            },
            window,
            cx,
        );
    }

    /// Say why nothing runs in the first cell that waits, and drop the queue.
    fn fail_queue(
        &mut self,
        id: Id,
        said: &str,
        detail: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session(id) else {
            return;
        };
        session.status = Status::Off;
        session.kernel = None;
        session.setup = None;
        let head = session.queue.pop_front();
        session.queue.clear();
        let said = if detail.is_empty() {
            said.to_owned()
        } else {
            format!("{said}\n{detail}")
        };
        match head {
            Some(head) => {
                let mut live = LiveOutputs::default();
                live.outputs.push(LiveOutputs::notice(&said));
                session.running = Some(Running {
                    key: head.key,
                    live,
                    started: Instant::now(),
                });
                self.keep_run(id, None, window, cx);
            }
            None => self.say_of(id, &said, cx),
        }
        cx.notify();
    }

    pub(super) fn interrupt_kernel(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        match (&session.running, &mut session.kernel) {
            (Some(_), Some((kernel, _))) => {
                kernel.interrupt();
                session.interrupted = Some(Instant::now());
            }
            // Cells that wait for a kernel that starts have nothing to interrupt.
            _ => session.queue.clear(),
        }
        cx.notify();
    }

    /// End the kernel and start another one; what the running cell printed so far is kept.
    pub(super) fn restart_kernel(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session(id) {
            session.queue.clear();
            session.kernel = None;
            session.status = Status::Off;
        }
        self.keep_run(id, None, window, cx);
        self.start_kernel(id, window, cx);
    }

    /// Take `python` for this notebook; a running kernel is replaced.
    fn take_python(
        &mut self,
        id: Id,
        python: Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session(id) else {
            return;
        };
        session.environment = Some(python);
        session.picker = None;
        let asked = session.setup.take().is_some_and(|setup| !setup.working);
        let running = session.status != Status::Off;
        if running {
            self.restart_kernel(id, window, cx);
        } else if asked && self.session(id).is_some_and(|session| session.busy()) {
            self.start_kernel(id, window, cx);
        }
        cx.notify();
    }

    pub(super) fn choose_python(
        &mut self,
        id: Id,
        python: Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.take_python(id, python, window, cx);
    }

    /// Open the list of Pythons, or close it.
    pub(super) fn toggle_picker(&mut self, id: Id, window: &Window, cx: &mut Context<Self>) {
        let Some((_, path, root)) = self.notebook_of(id) else {
            return;
        };
        let Some(session) = self.session(id) else {
            return;
        };
        cx.notify();
        if session.picker.take().is_some() {
            return;
        }
        session.picker = Some(Picker::Looking);
        let trusted = session.trusted;
        let found = cx
            .background_spawn(async move { python_environments(&path, root.as_deref(), trusted) });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(picker) = this.session(id).and_then(|session| session.picker.as_mut()) {
                    *picker = Picker::Found(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ask for a program and take it when it is a Python.
    pub(super) fn browse_python(id: Id, window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Browse for Python…").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths
                .first()
                .map(|path| path.to_string_lossy().into_owned())
            else {
                return;
            };
            let described = cx
                .background_spawn(async move { describe_python(&path) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match described {
                Some(python) => this.take_python(id, python, window, cx),
                None => this.say_of(id, tr("That file is not a Python interpreter."), cx),
            });
        })
        .detach();
    }

    /// Offer to make a `.venv` from a Python of `PATH`.
    pub(super) fn offer_venv(&mut self, id: Id, base: Environment, cx: &mut Context<Self>) {
        if let Some(session) = self.session(id).filter(|session| session.trusted) {
            session.picker = None;
            session.setup = Some(Setup {
                base,
                venv: true,
                working: false,
                error: None,
            });
            cx.notify();
        }
    }

    pub(super) fn cancel_setup(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some(session) = self.session(id) {
            session.setup = None;
            if session.status == Status::Off {
                session.queue.clear();
            }
            cx.notify();
        }
    }

    /// The command that the panel of the setup runs, to copy and run by hand.
    pub(super) fn setup_command(&self, id: Id) -> Option<String> {
        let (view, path, root) = self.notebook_of(id)?;
        let setup = view.session.setup.as_ref()?;
        let folder = setup.venv.then(|| venv_parent(&path, root.as_deref()));
        Some(orcxide_core::notebook::setup_command(
            &setup.base.path,
            folder.as_deref(),
        ))
    }

    /// Install ipykernel, or make the `.venv`, as the panel says.
    pub(super) fn set_up_kernel(&mut self, id: Id, window: &Window, cx: &mut Context<Self>) {
        let Some((view, path, root)) = self.notebook_of(id) else {
            return;
        };
        let Some(setup) = view.session.setup.as_ref().filter(|setup| !setup.working) else {
            return;
        };
        let (python, venv) = (setup.base.clone(), setup.venv);
        if let Some(setup) = self.session(id).and_then(|session| session.setup.as_mut()) {
            setup.working = true;
            setup.error = None;
        }
        cx.notify();
        let done = cx.background_spawn(async move {
            if venv {
                create_venv(&python.path, &venv_parent(&path, root.as_deref()))
            } else {
                install_ipykernel(&python.path).map(|()| python)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(session) = this.session(id) else {
                    return;
                };
                // It was cancelled or replaced meanwhile.
                let Some(setup) = session.setup.as_mut().filter(|setup| setup.working) else {
                    return;
                };
                match done {
                    Ok(python) => {
                        session.setup = None;
                        session.environment = Some(python);
                        this.start_kernel(id, window, cx);
                    }
                    Err(why) => {
                        setup.working = false;
                        setup.error = Some(why);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the panel of the setup asks, as its title and what follows.
    pub(super) fn setup_text(&self, id: Id) -> Option<(String, String)> {
        let (view, path, root) = self.notebook_of(id)?;
        let setup = view.session.setup.as_ref()?;
        let parent = venv_parent(&path, root.as_deref());
        let folder = parent
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned());
        let env = setup.base.name.as_str();
        let (title, text) = match (setup.venv, setup.working) {
            (false, false) => (
                tr("Install ipykernel?"),
                trf(
                    "Running cells with '{}' requires the ipykernel package.",
                    &[env],
                ),
            ),
            (true, false) => (
                tr("Create a virtual environment?"),
                trf(
                    "orcxide will create a .venv in {} from '{}', install ipykernel into it, and run this notebook there.",
                    &[&folder, env],
                ),
            ),
            (false, true) => (
                tr("Installing ipykernel…"),
                trf(
                    "Installing ipykernel into '{}' with pip. This can take a minute.",
                    &[env],
                ),
            ),
            (true, true) => (
                tr("Creating virtual environment…"),
                trf(
                    "Creating .venv in {} and installing ipykernel into it. This can take a minute.",
                    &[&folder],
                ),
            ),
        };
        Some((title.to_owned(), text))
    }

    /// The state of the kernel of the notebook that is shown, for tests.
    #[cfg(test)]
    pub(in crate::workbench) fn kernel_state(&self) -> (bool, bool, Option<String>) {
        let view = self.file().and_then(|file| file.notebook.as_ref());
        view.map_or((false, false, None), |view| {
            let session = &view.session;
            let setup = session.setup.as_ref().map(|setup| setup.base.name.clone());
            (session.busy(), session.status == Status::Ready, setup)
        })
    }

    /// Ask for every code cell of the notebook that is shown to be run, for tests.
    #[cfg(test)]
    pub(in crate::workbench) fn run_shown_notebook(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.file().expect("a file").id;
        self.run_all(id, window, cx);
    }
}
