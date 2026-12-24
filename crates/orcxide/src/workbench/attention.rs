//! Telling the user that an agent wants them, and keeping the machine awake while agents work.

use crate::i18n::tr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;

use gpui_kit::{Context, Window};
use orcxide_core::BotSettings;

use super::{Id, Workbench};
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

/// Show a notification, and wait for what is done with it: whether it was clicked.
fn notify(program: &Path, title: &str, body: &str) -> io::Result<bool> {
    let ask = |actions: &[&str]| {
        Command::new(program)
            .arg("--app-name=orcxide")
            .args(actions)
            .arg("--")
            .args([title, body])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
    };
    // The action of a click on the notification itself; its name is printed once it is chosen.
    let output = ask(&["--action=default=Show"])?;
    if !output.status.success() {
        // A `notify-send` that knows no actions still shows the notification.
        ask(&[])?;
        return Ok(false);
    }
    Ok(output.stdout.trim_ascii() == b"default")
}

/// Whether the switches of a bot let this be said.
const fn says(bot: &BotSettings, status: Status) -> bool {
    let of = bot.notifications;
    !bot.muted
        && match status {
            Status::Waiting => of.needs_permission,
            Status::Done => of.task_complete,
            Status::Failed => of.could_not_finish,
            Status::Running | Status::Working => true,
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

    /// An agent came to `status` in the tab `tab`, which the user does not look at.
    pub(super) fn call_for(
        &self,
        tab: Id,
        agent: &str,
        workspace: Option<&Path>,
        status: Status,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(said) = wants_the_user(status).map(tr) else {
            return;
        };
        let bot = workspace.and_then(|path| self.bots.list.iter().find(|bot| bot.home == path));
        let unwanted = bot.is_some_and(|bot| !says(&bot.settings, status));
        let muted = workspace.is_some_and(|path| {
            self.sidebar
                .projects
                .iter()
                .any(|project| project.details.get(path).is_some_and(|d| d.muted))
        });
        if muted || unwanted || !self.notifications.enabled {
            return;
        }
        let place = workspace
            .and_then(Path::file_name)
            .map_or_default(|name| name.to_string_lossy().into_owned());
        let program = self.programs.notify.clone();
        let title = format!("{agent} {said}");
        let (clicked, click) = async_channel::bounded(1);
        // A thread of its own: it waits for as long as the notification is there.
        thread::spawn(move || match notify(&program, &title, &place) {
            Ok(true) => drop(clicked.send_blocking(())),
            Ok(false) => {}
            Err(error) => eprintln!("orcxide: {}: {error}", program.display()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if click.recv().await.is_ok() {
                let _ = this.update_in(cx, |this, window, cx| this.show_agent(tab, window, cx));
            }
        })
        .detach();
        if let Some(sound) = &self.notifications.sound {
            let mut play = Command::new(&self.programs.play);
            play.arg(sound);
            run(play);
        }
    }

    /// Bring the window and the tab `id` to the front, when that tab is still there.
    fn show_agent(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.workspaces.iter().find_map(|workspace| {
            let index = workspace.tabs.iter().position(|tab| tab.id == id)?;
            Some((workspace.path.clone(), index))
        });
        let Some((path, index)) = found else {
            return;
        };
        window.activate_window();
        self.palette = None;
        self.show_workspace(path, window, cx);
        self.show_tab(index, window, cx);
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

#[cfg(test)]
mod tests {
    use super::{BotSettings, Status, notify, says};
    use orcxide_core::BotNotifications;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn a_click_is_told_and_a_program_without_actions_still_notifies() {
        let root = std::env::temp_dir().join(format!("orcxide-notify-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("notify");
        let stand_in = |script: &str| {
            std::fs::write(&file, script).expect("write");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("mode");
        };
        stand_in("#!/bin/sh\necho default\n");
        assert!(notify(&file, "a", "b").expect("run"));
        // Closed without a click.
        stand_in("#!/bin/sh\n");
        assert!(!notify(&file, "a", "b").expect("run"));
        let said = root.join("said");
        stand_in(&format!(
            "#!/bin/sh\ncase \"$2\" in --action*) exit 1;; esac\necho \"$*\" > {}\n",
            said.display()
        ));
        assert!(!notify(&file, "a", "b").expect("run"));
        let said = std::fs::read_to_string(said).expect("said");
        assert_eq!(said, "--app-name=orcxide -- a b\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_switches_of_a_bot_choose_what_is_said() {
        let mut bot = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
        };
        assert!(says(&bot, Status::Waiting) && says(&bot, Status::Done));
        assert!(says(&bot, Status::Failed));
        bot.notifications.task_complete = false;
        assert!(says(&bot, Status::Waiting) && !says(&bot, Status::Done));
        bot.muted = true;
        assert!(!says(&bot, Status::Waiting) && !says(&bot, Status::Failed));
    }
}
