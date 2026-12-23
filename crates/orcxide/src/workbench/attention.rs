//! Telling the user that an agent wants them, and keeping the machine awake while agents work.

use crate::i18n::tr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;

use super::Workbench;
use crate::config::NotificationsConfig;
use crate::status::Status;

/// The programs that are run for this; others stand in for them in tests.
pub(super) struct Programs {
    pub(super) notify: PathBuf,
    /// Holds off sleep for as long as its standard input is open.
    pub(super) inhibit: Vec<String>,
    pub(super) play: PathBuf,
}

impl Default for Programs {
    fn default() -> Self {
        // Tests must not show anything on the desktop of whoever runs them.
        let real = |name: &str| if cfg!(test) { "true" } else { name }.to_owned();
        Self {
            notify: real("notify-send").into(),
            inhibit: [
                "systemd-inhibit",
                "--what=idle:sleep",
                "--who=orcxide",
                "--why=Agents are working",
                "cat",
            ]
            .map(real)
            .to_vec(),
            play: real("pw-play").into(),
        }
    }
}

/// The program that holds the machine awake; closing its input ends it, also when orcxide dies.
pub(super) struct Awake(Child);

impl Drop for Awake {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/// Start a program and forget it.
fn run(mut command: Command) {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            thread::spawn(move || child.wait());
        }
        Err(error) => eprintln!("orcxide: {}: {error}", command.get_program().display()),
    }
}

/// What to say about a new status, if it wants the user.
const fn wants_the_user(status: Status) -> Option<&'static str> {
    match status {
        Status::Waiting => Some("asks for input"),
        Status::Done => Some("is done"),
        Status::Failed => Some("failed"),
        Status::Running | Status::Working => None,
    }
}

impl Workbench {
    pub fn set_notifications(&mut self, notifications: NotificationsConfig) {
        self.notifications = notifications;
    }

    /// An agent came to `status` in a tab the user does not look at.
    pub(super) fn call_for(&self, agent: &str, workspace: Option<&Path>, status: Status) {
        let Some(said) = wants_the_user(status).map(tr) else {
            return;
        };
        let muted = workspace.is_some_and(|path| {
            self.sidebar
                .projects
                .iter()
                .any(|project| project.details.get(path).is_some_and(|d| d.muted))
        });
        if muted || !self.notifications.enabled {
            return;
        }
        let place = workspace
            .and_then(Path::file_name)
            .map_or_default(|name| name.to_string_lossy().into_owned());
        let mut notify = Command::new(&self.programs.notify);
        notify
            .args(["--app-name=orcxide", "--"])
            .arg(format!("{agent} {said}"))
            .arg(place);
        run(notify);
        if let Some(sound) = &self.notifications.sound {
            let mut play = Command::new(&self.programs.play);
            play.arg(sound);
            run(play);
        }
    }

    /// Hold the machine awake exactly while an agent works.
    pub(super) fn keep_awake(&mut self) {
        let working = self.notifications.keep_awake
            && self
                .workspaces
                .iter()
                .flat_map(|w| &w.tabs)
                .any(|tab| tab.status == Some(Status::Working));
        if !working {
            self.awake = None;
        } else if self.awake.is_none()
            && let Some((program, arguments)) = self.programs.inhibit.split_first()
        {
            self.awake = Command::new(program)
                .args(arguments)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(Awake)
                .map_err(|error| eprintln!("orcxide: {program}: {error}"))
                .ok();
        }
    }
}
