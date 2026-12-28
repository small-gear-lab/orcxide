// Finding a Python for a notebook, getting ipykernel into it and talking to the kernel follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/notebook/notebook-kernel.ts
//   src/main/notebook/python-environments.ts
//   src/shared/editor/notebooks/notebook-venv-location.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Python programs of a notebook and the kernel that one of them runs. All of this blocks, save for the kernel
//! once it was started.

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};

const BRIDGE: &str = include_str!("kernel-bridge.py");
const PROBE: &str = "import sys, platform; print(sys.executable); print(platform.python_version())";
/// The interpreter inside a virtual environment.
pub const VENV_PYTHON: &str = "bin/python";
const WORKSPACE_ENVIRONMENTS: [&str; 2] = [".venv", ".conda"];
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const VENV_TIMEOUT: Duration = Duration::from_mins(2);
const INSTALL_TIMEOUT: Duration = Duration::from_mins(10);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// How much of what was printed on the way to a failure is kept.
const SAID: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub path: String,
    pub name: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Environments {
    /// Those of the folders of the notebook, the nearest first.
    pub workspace: Vec<Environment>,
    pub path: Vec<Environment>,
}

/// Keep the end of what a pipe says.
fn tail(mut from: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buffer = [0; 1024];
        while let Ok(read @ 1..) = from.read(&mut buffer) {
            kept.extend_from_slice(&buffer[..read]);
            kept.drain(..kept.len().saturating_sub(SAID));
        }
        String::from_utf8_lossy(&kept).trim().to_owned()
    })
}

fn stop(child: &mut Child) {
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    let _ = child.wait();
}

/// Run a program to its end and give what it printed, or why it failed.
fn run(program: &str, arguments: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(arguments)
        // Python looks for modules in the folder it is run in: not one that a repository can fill.
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| error.to_string())?;
    let out = child.stdout.take().map(tail);
    let errors = child.stderr.take().map(tail);
    let until = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() > until {
            stop(&mut child);
            return Err(crate::words::said("Timed out.", &[]));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let said = |thread: Option<thread::JoinHandle<String>>| {
        thread.and_then(|t| t.join().ok()).unwrap_or_default()
    };
    let (out, errors) = (said(out), said(errors));
    if status.success() {
        return Ok(out);
    }
    Err([errors, out, status.to_string()]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or_default())
}

/// The folder of the virtual environment that a program is in.
fn environment_folder(program: &Path) -> Option<&Path> {
    let parent = program.parent()?;
    [parent.parent(), Some(parent)]
        .into_iter()
        .flatten()
        .find(|folder| folder.join("pyvenv.cfg").exists() || folder.join("conda-meta").exists())
}

fn name_of(program: &str) -> String {
    let path = Path::new(program);
    environment_folder(path)
        .unwrap_or(path)
        .file_name()
        .map_or_else(|| program.to_owned(), |n| n.to_string_lossy().into_owned())
}

fn probe(program: &str) -> Option<(String, String)> {
    let said = run(program, &["-c", PROBE], PROBE_TIMEOUT).ok()?;
    let mut lines = said.lines();
    Some((lines.next()?.to_owned(), lines.next()?.to_owned()))
}

/// What the program at `path` says of itself. It is run for that.
#[must_use]
pub fn describe_python(path: &str) -> Option<Environment> {
    let (path, version) = probe(path)?;
    Some(Environment {
        name: name_of(&path),
        path,
        version: Some(version),
    })
}

/// What the files of an environment tell, without running anything of it.
fn describe_without_running(program: String) -> Environment {
    let version = environment_folder(Path::new(&program)).and_then(|folder| {
        // Only the start of a file that a repository may have linked to anything.
        let mut text = String::new();
        let config = folder.join("pyvenv.cfg");
        if fs::metadata(&config).ok()?.is_file() {
            fs::File::open(config)
                .ok()?
                .take(64 * 1024)
                .read_to_string(&mut text)
                .ok()?;
        }
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            matches!(key.trim(), "version" | "version_info").then(|| value.trim().to_owned())
        })
    });
    Environment {
        name: name_of(&program),
        path: program,
        version,
    }
}

/// The interpreters of `.venv` and `.conda` folders from that of the notebook up to the root of the workspace.
fn workspace_pythons(notebook: &Path, root: Option<&Path>) -> Vec<String> {
    let mut found = Vec::new();
    let mut folder = notebook.parent();
    while let Some(here) = folder {
        for environment in WORKSPACE_ENVIRONMENTS {
            let program = here.join(environment).join(VENV_PYTHON);
            if program.exists() {
                found.push(program.to_string_lossy().into_owned());
            }
        }
        if !root.is_some_and(|root| here != root && here.starts_with(root)) {
            break;
        }
        folder = here.parent();
    }
    found
}

/// The Pythons for a notebook. Those of a repository are run only when `trusted`: it may have brought any program.
#[must_use]
pub fn python_environments(notebook: &Path, root: Option<&Path>, trusted: bool) -> Environments {
    let workspace = workspace_pythons(notebook, root).into_iter();
    let workspace = if trusted {
        workspace
            .filter_map(|program| {
                // Its own path: what it calls itself can be the Python that the environment was made of.
                let (_, version) = probe(&program)?;
                Some(Environment {
                    name: name_of(&program),
                    path: program,
                    version: Some(version),
                })
            })
            .collect()
    } else {
        workspace.map(describe_without_running).collect()
    };
    let mut seen = HashSet::new();
    let path = ["python3", "python"]
        .iter()
        .filter_map(|command| {
            let (path, version) = probe(command)?;
            seen.insert(path.clone()).then(|| Environment {
                path,
                name: (*command).to_owned(),
                version: Some(version),
            })
        })
        .collect();
    Environments { workspace, path }
}

/// # Errors
///
/// With what pip or the import said.
pub fn install_ipykernel(python: &str) -> Result<(), String> {
    let pip = ["-m", "pip", "install", "-U", "ipykernel"];
    let mut installed = run(python, &pip, INSTALL_TIMEOUT);
    // Environments of uv may have no pip; the standard library brings one.
    if matches!(&installed, Err(why) if why.contains("No module named pip")) {
        let _ = run(python, &["-m", "ensurepip"], INSTALL_TIMEOUT);
        installed = run(python, &pip, INSTALL_TIMEOUT);
    }
    installed?;
    // That pip succeeded does not say that what is native in it can be loaded.
    run(
        python,
        &["-c", "import ipykernel, jupyter_client.manager"],
        PROBE_TIMEOUT,
    )
    .map(drop)
}

/// What installing ipykernel into `python` runs, or making a `.venv` in `folder` from it first; for a person to
/// copy and run.
#[must_use]
pub fn setup_command(python: &str, folder: Option<&Path>) -> String {
    let quoted = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let install = |python: &str| format!("{} -m pip install -U ipykernel", quoted(python));
    folder.map_or_else(
        || install(python),
        |folder| {
            let venv = folder.join(".venv");
            format!(
                "{} -m venv {} && {}",
                quoted(python),
                quoted(&venv.to_string_lossy()),
                install(&venv.join(VENV_PYTHON).to_string_lossy())
            )
        },
    )
}

/// The folder a new `.venv` goes in: the root of the workspace that the notebook is in, else its own folder.
#[must_use]
pub fn venv_parent(notebook: &Path, root: Option<&Path>) -> PathBuf {
    match root {
        Some(root) if notebook.starts_with(root) => root.to_path_buf(),
        _ => notebook.parent().map_or_default(Path::to_path_buf),
    }
}

/// Make a `.venv` in `parent` with `python`, and ipykernel in it.
///
/// # Errors
///
/// With what failed.
pub fn create_venv(python: &str, parent: &Path) -> Result<Environment, String> {
    let folder = parent.join(".venv");
    let program = folder.join(VENV_PYTHON).to_string_lossy().into_owned();
    // Making one that is there again could switch its Python and strand what is installed.
    if !Path::new(&program).exists() {
        let folder = folder.to_string_lossy().into_owned();
        run(python, &["-m", "venv", &folder], VENV_TIMEOUT)?;
    }
    install_ipykernel(&program)?;
    let (_, version) = probe(&program).ok_or_else(|| {
        crate::words::said("{} did not run after it was created.", &[&program.clone()])
    })?;
    Ok(Environment {
        name: name_of(&program),
        path: program,
        version: Some(version),
    })
}

/// What a kernel says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Ready,
    MissingIpykernel {
        externally_managed: bool,
    },
    /// It could not be started.
    Failed(String),
    /// A message of the kernel of the type `of`, such as `stream`.
    Output {
        of: String,
        content: Value,
    },
    /// The running code came to its end.
    Done {
        ok: bool,
        count: Option<i64>,
    },
    /// It ended by itself.
    Exit(String),
}

fn frame_of(line: &str) -> Option<Frame> {
    let mut value: Value = serde_json::from_str(line).ok()?;
    let of = value["type"].as_str()?.to_owned();
    Some(match of.as_str() {
        "ready" => Frame::Ready,
        "missing" => Frame::MissingIpykernel {
            externally_managed: value["externallyManaged"] == true,
        },
        "done" => Frame::Done {
            ok: value["status"] == "ok",
            count: value["execution_count"].as_i64(),
        },
        "stream"
        | "display_data"
        | "execute_result"
        | "update_display_data"
        | "clear_output"
        | "error" => Frame::Output {
            of,
            content: value["content"].take(),
        },
        _ => return None,
    })
}

/// A running kernel. Dropping it ends it.
#[derive(Debug)]
pub struct Kernel {
    commands: Option<ChildStdin>,
    /// Tells the thread that waits for the process that it was asked to end.
    stopping: mpsc::Sender<()>,
}

impl Kernel {
    /// Start the kernel of `python` in `folder`, and give what it says.
    ///
    /// # Errors
    ///
    /// When the program cannot be run.
    pub fn start(python: &str, folder: &Path) -> io::Result<(Self, Receiver<Frame>)> {
        let mut child = Command::new(python)
            .args(["-c", BRIDGE])
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()?;
        let commands = child.stdin.take();
        let errors = child.stderr.take().map(tail);
        let out = child.stdout.take();
        let (frames, said) = mpsc::channel();
        let (stopping, stopped) = mpsc::channel::<()>();
        thread::spawn(move || {
            let mut started = false;
            let mut told = false;
            let reading = frames.clone();
            let reader = thread::spawn(move || {
                for line in out.into_iter().flat_map(|o| BufReader::new(o).lines()) {
                    let Ok(line) = line else { break };
                    if let Some(frame) = frame_of(&line) {
                        started |= frame == Frame::Ready;
                        told |= matches!(frame, Frame::MissingIpykernel { .. });
                        if reading.send(frame).is_err() {
                            break;
                        }
                    }
                }
                (started, told)
            });
            // Until it ends by itself, or is asked to and does not.
            let mut asked = None;
            let status = loop {
                if let Ok(Some(status)) = child.try_wait() {
                    break status.to_string();
                }
                if asked.is_none() && !matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty))
                {
                    asked = Some(Instant::now());
                }
                if asked.is_some_and(|at: Instant| at.elapsed() > SHUTDOWN_GRACE) {
                    stop(&mut child);
                }
                thread::sleep(Duration::from_millis(50));
            };
            let (started, told) = reader.join().unwrap_or_default();
            let said = errors.and_then(|e| e.join().ok()).unwrap_or_default();
            let why = if said.is_empty() { status } else { said };
            if asked.is_none() && !told {
                let _ = frames.send(if started {
                    Frame::Exit(why)
                } else {
                    Frame::Failed(why)
                });
            }
        });
        Ok((Self { commands, stopping }, said))
    }

    fn send(&mut self, command: &Value) {
        if let Some(commands) = &mut self.commands {
            // That it is gone is said by its frames.
            let _ = writeln!(commands, "{command}").and_then(|()| commands.flush());
        }
    }

    pub fn execute(&mut self, code: &str) {
        self.send(&json!({"op": "execute", "code": code}));
    }

    pub fn interrupt(&mut self) {
        self.send(&json!({"op": "interrupt"}));
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        // The end of its input asks the bridge to shut the kernel down.
        self.commands = None;
        let _ = self.stopping.send(());
    }
}
