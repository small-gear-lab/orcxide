// The titles of the notifications, the terminal bell, its cooldown and the test notification follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/ipc/notifications/notification-options.ts
//   src/shared/notifications/notification-burst-cooldown.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Telling the user that an agent wants them, and keeping the machine awake while agents work.

use crate::i18n::{tr, trf};
use crate::launcher_badge::LauncherBadge;
use crate::outcome::Outcome;
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, WeakEntity,
    Window, div,
};
use orcxide_core::{Bot, BotSettings, limit_cut};

use super::announced::Announced;
use super::chat::meters::clock;
use super::listing::{hidden, name_of};
use super::rates::Provider;
use super::{Id, Tab, Workbench};
use crate::backend::Backend;
use crate::config::{KeepAwake, NotificationsConfig, UnreadBadge};
use crate::said::{Said, cut};
use crate::sounds;
use crate::status::{Status, permission_file, question_file};

/// What comes this soon after a notification of the same workspace says nothing more.
const COOLDOWN: Duration = Duration::from_secs(5);
/// Without input for this long, the user is not looking, whatever window is focused.
const AWAY: Duration = Duration::from_secs(180);
/// How long a bell waits, so that the finished turn of an agent that rang it is told in its place.
const BELL_GRACE: Duration = Duration::from_millis(250);
/// As `BELL_GRACE`, where an agent works, whose end is read from what it reports.
const BELL_GRACE_OF_AGENT: Duration = Duration::from_millis(1500);
/// An agent that has reported nothing for this long no longer keeps the computer awake.
const SILENT: Duration = Duration::from_hours(2);
/// The longest names in a title.
const TITLE: usize = 80;

/// Orca's burst cooldown: when a workspace, or one tab of it, was last told of.
#[derive(Default)]
pub(super) struct Burst(HashMap<(Option<PathBuf>, Option<Id>), Instant>);

impl Burst {
    fn reserve(&mut self, key: (Option<PathBuf>, Option<Id>), now: Instant) -> bool {
        self.0.retain(|_, at| now.duration_since(*at) < COOLDOWN);
        let free = !self.0.contains_key(&key);
        if free {
            self.0.insert(key, now);
        }
        free
    }

    /// Whether the tab `tab` of `workspace` may be told of now. Finished turns and bells of one workspace make one
    /// notification; a tab that waits for input yields only to its own.
    fn take(&mut self, workspace: Option<&Path>, tab: Id, asks: bool, now: Instant) -> bool {
        let of_workspace = (workspace.map(Path::to_path_buf), None);
        let of_tab = (of_workspace.0.clone(), Some(tab));
        let key = if asks { &of_tab } else { &of_workspace };
        if !self.reserve(key.clone(), now) {
            return false;
        }
        // Both begin again, so that the bell of this tab does not repeat it.
        for key in [of_workspace, of_tab] {
            self.0.insert(key, now);
        }
        true
    }
}

/// The programs that are run for this; others stand in for them in tests.
pub(super) struct Programs {
    pub(super) notify: PathBuf,
    /// Closes the notification whose number is put after these.
    pub(super) close: Vec<String>,
    /// Holds off sleep for as long as its standard input is open.
    pub(super) inhibit: Vec<String>,
    /// As `inhibit`, for the screen.
    pub(super) screen: Vec<String>,
    pub(super) play: PathBuf,
    /// The number on the icon of a dock.
    pub(super) badge: LauncherBadge,
}

impl Default for Programs {
    fn default() -> Self {
        // Tests must not show anything on the desktop of whoever runs them.
        let real = |name: &str| if cfg!(test) { "true" } else { name }.to_owned();
        Self {
            badge: LauncherBadge::default(),
            notify: real("notify-send").into(),
            close: if cfg!(test) {
                vec!["true".to_owned()]
            } else {
                [
                    "gdbus",
                    "call",
                    "--session",
                    "--dest",
                    "org.freedesktop.Notifications",
                    "--object-path",
                    "/org/freedesktop/Notifications",
                    "--method",
                    "org.freedesktop.Notifications.CloseNotification",
                ]
                .map(str::to_owned)
                .to_vec()
            },
            inhibit: [
                "systemd-inhibit",
                // As Orca, the lid does not put it to sleep either.
                "--what=idle:sleep:handle-lid-switch",
                "--who=orcxide",
                "--why=Agents are working",
                "cat",
            ]
            .map(real)
            .to_vec(),
            screen: if cfg!(test) {
                vec!["true".to_owned()]
            } else {
                // This program itself.
                std::env::current_exe().map_or_else(
                    |_| Vec::new(),
                    |program| {
                        let program = program.to_string_lossy().into_owned();
                        vec![program, crate::screen_awake::COMMAND.to_owned()]
                    },
                )
            },
            play: real("pw-play").into(),
        }
    }
}

/// How Orca calls a mode.
const fn mode_name(mode: KeepAwake) -> &'static str {
    match mode {
        KeepAwake::On => "On",
        KeepAwake::Auto => "Agent",
        KeepAwake::Off => "Off",
    }
}

fn two_lines(name: &'static str, said: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        div().flex().flex_col().child(tr(name)).child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(said)),
        )
    })
}

/// A menu item that changes the setting of `key`.
fn changing(
    item: PopupMenuItem,
    workbench: &WeakEntity<Workbench>,
    key: &'static str,
    wanted: Option<&'static str>,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    item.on_click(move |_, window, cx| {
        let _ = workbench.update(cx, |this, cx| {
            this.change_setting(key, wanted, window, cx);
        });
    })
}

/// What is held while the computer is kept awake, and what was told lately.
#[derive(Default)]
pub(super) struct Attention {
    pub(super) sleep: Option<Awake>,
    screen: Option<Awake>,
    burst: Burst,
    pub(super) announced: Announced,
    /// What became of the last test notification: a heading, and what to do about it.
    pub(super) tested: Option<(&'static str, Option<&'static str>)>,
    /// When the window last had input; `None` until it has had any, when the user has just opened it.
    last_input: Option<Instant>,
    /// The tabs that are unread only because the user was away from the window that shows them.
    pub(super) unseen: HashSet<Id>,
}

impl Attention {
    /// The user did something in the window.
    pub(super) fn input(&mut self) {
        self.last_input = Some(Instant::now());
    }

    // As `agent-auto-ack-presence.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
    // Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    pub(super) fn present(&self) -> bool {
        self.last_input.is_none_or(|at| at.elapsed() < AWAY)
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
pub(super) fn run(mut command: Command) {
    command.stdout(Stdio::null()).stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            thread::spawn(move || child.wait());
        }
        Err(error) => eprintln!("orcxide: {}: {error}", command.get_program().display()),
    }
}

/// Show a notification, and wait for what is done with it: whether it was clicked. `shown` is given its number
/// once it is on the desktop. A `quiet` one has no sound of the desktop.
pub(super) fn notify(
    program: &Path,
    title: &str,
    body: &str,
    quiet: bool,
    shown: impl FnOnce(u32),
) -> io::Result<bool> {
    let hint: &[&str] = if quiet {
        &["--hint=boolean:suppress-sound:true"]
    } else {
        &[]
    };
    let ask = |asked: &[&str]| {
        let mut command = Command::new(program);
        command
            .arg("--app-name=orcxide")
            .args(hint)
            .args(asked)
            .arg("--")
            .args([title, body])
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        command
    };
    // The number to close it by, and the action of a click on the notification itself, whose name is printed once it
    // is chosen.
    let mut child = ask(&["--print-id", "--action=default=Show"])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut shown = Some(shown);
    let mut clicked = false;
    let printed = child.stdout.take().map(BufReader::new);
    for line in printed.into_iter().flat_map(BufRead::lines) {
        let line = line?;
        if let Ok(number) = line.trim().parse() {
            if let Some(shown) = shown.take() {
                shown(number);
            }
        } else if line.trim() == "default" {
            clicked = true;
        }
    }
    if !child.wait()?.success() && shown.is_some() {
        // A `notify-send` that knows no actions still shows the notification.
        let ended = ask(&[]).stdout(Stdio::null()).status()?;
        if !ended.success() {
            return Err(io::Error::other(ended.to_string()));
        }
        return Ok(false);
    }
    Ok(clicked)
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

/// What to say about a new status, if it wants the user and its kind is wanted.
const fn wants_the_user(
    status: Status,
    ending: Option<Outcome>,
    of: &NotificationsConfig,
) -> Option<&'static str> {
    match status {
        // A turn that did not finish must not read as finished.
        Status::Done if of.kinds.agent_task_complete && ending.is_some() => match ending {
            Some(Outcome::Failure { .. }) => Some("failed"),
            _ => Some("stopped"),
        },
        Status::Waiting if of.kinds.agent_needs_input => Some("needs input"),
        Status::Done if of.kinds.agent_task_complete => Some("finished"),
        Status::Failed if of.kinds.agent_task_complete => Some("failed"),
        _ => None,
    }
}

impl Workbench {
    pub fn set_notifications(&mut self, notifications: NotificationsConfig) {
        self.notifications = notifications;
        self.keep_awake();
    }

    /// The switch of the status bar: the mode, and whether the screen stays on with it.
    // As `CaffeinateStatusSegment.tsx` of Orca (https://github.com/stablyai/orca), commit 482c3f7633df.
    // Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
    pub(super) fn keep_awake_segment(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mode = self.notifications.keep_awake;
        let screen = self.notifications.keep_screen_on;
        let active = self.attention.sleep.is_some();
        let tooltip = match mode {
            KeepAwake::On => "Keep computer awake: On",
            KeepAwake::Auto if active => "Keep computer awake: Active",
            KeepAwake::Auto => "Keep computer awake: Idle",
            KeepAwake::Off => "Keep computer awake: Off",
        };
        let status = format!(
            "{} · {}",
            tr(mode_name(mode)),
            tr(if active { "Active" } else { "Inactive" })
        );
        let workbench = cx.weak_entity();
        Button::new("status-awake")
            .debug_selector(|| "status-awake".to_owned())
            .ghost()
            .xsmall()
            .icon(
                Icon::new(IconName::Coffee)
                    .when(active, |icon| icon.text_color(cx.theme().foreground)),
            )
            .tooltip(tr(tooltip))
            .dropdown_menu(move |menu, _, _| {
                let title = format!("{} — {status}", tr("Keep computer awake"));
                let menu = menu.label(title).separator();
                let menu = [
                    (KeepAwake::On, "on", "Keep this computer awake continuously"),
                    (
                        KeepAwake::Auto,
                        "auto",
                        "Stay awake while an agent is working",
                    ),
                    (KeepAwake::Off, "off", "Allow normal system sleep behavior"),
                ]
                .into_iter()
                .fold(menu, |menu, (of, value, said)| {
                    let item = two_lines(mode_name(of), said).checked(mode == of);
                    menu.item(changing(
                        item,
                        &workbench,
                        "notifications.keep_awake",
                        Some(value),
                    ))
                });
                let off = mode == KeepAwake::Off;
                let item = two_lines("Keep the screen on", "Don’t let the screen turn off")
                    .checked(!off && screen)
                    .disabled(off);
                menu.separator().item(changing(
                    item,
                    &workbench,
                    "notifications.keep_screen_on",
                    None,
                ))
            })
    }

    /// The project and the name of the workspace at `path`, as the list shows them.
    pub(super) fn labels_of(&self, path: &Path) -> (Option<String>, String) {
        let file_name = |path: &Path| {
            path.file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned())
        };
        self.sidebar
            .projects
            .iter()
            .find_map(|project| {
                let found = project.worktrees.iter().find(|w| w.path == path)?;
                let repository = file_name(&project.repository.path);
                Some((Some(repository), name_of(project, found)))
            })
            .unwrap_or_else(|| (None, file_name(path)))
    }

    /// Whether nothing is to be said of the workspace at `path`, or of the SSH host `host`: the workspace was
    /// muted or is hidden from the list, or the host was muted.
    fn muted(&self, path: Option<&Path>, host: Option<&str>, cx: &gpui_kit::App) -> bool {
        let of = &self.notifications;
        let of_host =
            host.is_some_and(|host| of.sources.muted_hosts.iter().any(|muted| muted == host));
        of_host
            || path.is_some_and(|path| {
                let projects = &self.sidebar.projects;
                projects
                    .iter()
                    .any(|project| project.details.get(path).is_some_and(|d| d.muted))
                    || !of.sources.hidden_workspaces
                        && hidden(
                            projects,
                            path,
                            &self.kept.view.list.filters,
                            self.facts(path, cx),
                        )
            })
    }

    /// The SSH host of the tab `id`.
    fn host_of(&self, id: Id) -> Option<&str> {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.find(|tab| tab.id == id)?;
        tab.host.as_ref().map(|on| on.host.as_str())
    }

    /// Whether what the agent of the tab `id` came to is news for the agent it reports to, or for the bot that started
    /// it, and not for the user: a finished turn of a dispatched worker, and all but a permission prompt of an agent
    /// that a bot started. `status` is `None` for the bell of its terminal.
    // As `dispatched-worker-attention.ts` and `bot-spawned-agent-mute.ts` of Orca (https://github.com/stablyai/orca),
    // commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    fn for_another(&self, id: Id, workspace: Option<&Path>, status: Option<Status>) -> bool {
        let Some(tab) = self
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .find(|t| t.id == id)
        else {
            return false;
        };
        let panes: Vec<_> = tab
            .layout
            .panes()
            .iter()
            .filter_map(|pane| self.panes.get(pane))
            .collect();
        let files: Vec<&Path> = tab
            .status_file
            .iter()
            .chain(panes.iter().filter_map(|pane| pane.status_file.as_ref()))
            .map(PathBuf::as_path)
            .collect();
        let reports = self.bots.automations.as_ref().is_some_and(|store| {
            let daemon = match &self.backend {
                Backend::Daemon(client) => Some(client.since.as_str()),
                Backend::Local(_) => None,
            };
            let sessions: Vec<u64> = panes.iter().filter_map(|pane| pane.session).collect();
            crate::cli::reports_to_another(store, daemon, &sessions, &files)
        });
        let home = |path: &Path| self.bots.list.iter().any(|bot| bot.home == path);
        let parents = self.parents();
        let below = workspace.is_some_and(|path| {
            std::iter::successors(parents.get(path), |at| parents.get(*at)).any(|at| home(at))
        });
        let spawned = below || reports && workspace.is_some_and(home);
        // A prompt for a permission stays loud, so that a blocked agent does not stall unseen.
        let permission = |file: &&Path| permission_file(file).exists();
        let question =
            files.iter().any(|file| question_file(file).exists()) && !files.iter().any(permission);
        match status {
            Some(Status::Done | Status::Failed) => reports || below,
            Some(Status::Waiting) => spawned && question,
            Some(Status::Running | Status::Working) => false,
            None => spawned && !files.iter().any(permission),
        }
    }

    /// An agent came to `status` in the tab `tab`; `said` is what it said last.
    pub(super) fn call_for(
        &mut self,
        tab: Id,
        agent: &str,
        workspace: Option<&Path>,
        (status, ending, said): (Status, Option<Outcome>, Option<&Said>),
        window: &Window,
        cx: &Context<Self>,
    ) {
        let ending = ending.filter(|_| status == Status::Done);
        let Some(state) = wants_the_user(status, ending, &self.notifications).map(tr) else {
            return;
        };
        let bot = workspace.and_then(|path| self.bots.list.iter().find(|bot| bot.home == path));
        let of_bot = match ending {
            Some(Outcome::Failure { .. }) => Status::Failed,
            _ => status,
        };
        let unwanted = bot.is_some_and(|bot| !says(&bot.settings, of_bot));
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let file = tabs
            .find(|t| t.id == tab)
            .and_then(|t| t.status_file.as_deref());
        let unwanted = unwanted || file.is_some_and(|file| self.muted_by_group(file));
        if self.muted(workspace, self.host_of(tab), cx)
            || unwanted
            || !self.notifications.enabled
            || self.for_another(tab, workspace, Some(status))
        {
            return;
        }
        let place = workspace.map_or_else(
            || tr("workspace").to_owned(),
            |path| match self.labels_of(path) {
                (Some(repository), name) => format!("{repository} / {name}"),
                (None, name) => name,
            },
        );
        // A snoozed thread is quiet about a turn that ends well.
        let urgent = status != Status::Done || matches!(ending, Some(Outcome::Failure { .. }));
        if self.thread_keeps_quiet(tab, urgent) {
            return;
        }
        let title = format!("{} - {agent} {state}", cut(&place, TITLE));
        let limit = matches!(ending, Some(Outcome::Failure { .. }))
            .then(|| self.limit_reached(tab, agent, ending))
            .flatten();
        // What it said of an earlier turn is not why it failed.
        let body = limit
            .or_else(|| {
                said.filter(|_| status != Status::Failed)
                    .and_then(Said::body)
            })
            .unwrap_or_else(|| format!("{agent} {state}."));
        let asks = status == Status::Waiting;
        if self
            .attention
            .burst
            .take(workspace, tab, asks, Instant::now())
        {
            // The pane of a split that came to this.
            let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
            let pane = tabs.find(|t| t.id == tab).and_then(|t| {
                let spoke = |id: &Id| {
                    let pane = self.panes.get(id);
                    pane.is_some_and(|pane| pane.status == Some(status))
                };
                t.layout.panes().into_iter().find(spoke)
            });
            self.show_notification(Some((tab, pane)), title, body, window, cx);
        }
    }

    /// Why a failed turn of the tab `id` failed, when a usage limit ended it: in Orca's words, with when it resets.
    fn limit_reached(&self, id: Id, agent: &str, ending: Option<Outcome>) -> Option<String> {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs.find(|tab| tab.id == id)?;
        let file = tab.status_file.as_deref()?;
        let (kind, account) = match tab.agent.as_deref()?.split_once(':') {
            Some((kind, account)) => (kind, Some(account)),
            None => (tab.agent.as_deref()?, None),
        };
        let cut = std::fs::read_to_string(file.with_extension("transcript"))
            .ok()
            .and_then(|path| limit_cut(kind, Path::new(path.trim())));
        if cut.is_none() && ending != Some(Outcome::Failure { rate_limit: true }) {
            return None;
        }
        // Claude Code records no time of its reset: the usage of the account says it.
        let resets = cut.and_then(|cut| cut.resets).or_else(|| {
            let provider = match kind {
                "claude" => Provider::Claude,
                "codex" => Provider::Codex,
                _ => return None,
            };
            let reading = self.rates.account(provider, account)?.reading.as_ref()?;
            let spent = reading.windows().filter(|l| l.used_percent >= 100.);
            spent.filter_map(|l| l.resets).max()
        });
        let lead = trf("{} hit its usage limit.", &[agent]);
        let resets = resets.filter(|&at| at > super::rates::now());
        let resets = resets.and_then(|at| i64::try_from(at).ok());
        Some(match resets {
            Some(at) => format!("{lead} {}", trf("It resets at {}.", &[&clock(at)])),
            None => lead,
        })
    }

    /// The program in the pane `pane` rang the bell of its terminal.
    pub(super) fn rung(&mut self, pane: Id, window: &Window, cx: &mut Context<Self>) {
        let looking = window.is_window_active();
        let found = self.workspaces.iter().enumerate().find_map(|(at, w)| {
            let index = w
                .tabs
                .iter()
                .position(|t| t.layout.panes().contains(&pane))?;
            Some((at, index))
        });
        let Some((at, index)) = found else {
            return;
        };
        let workspace = self.workspaces[at].path.clone();
        if self.for_another(
            self.workspaces[at].tabs[index].id,
            workspace.as_deref(),
            None,
        ) {
            return;
        }
        let shown = looking && self.on_screen(at, index);
        let seen = shown && self.attention.present();
        // Orca keeps quiet for the whole workspace that is shown in the focused window.
        let in_shown = looking && at == self.active;
        let tab = &mut self.workspaces[at].tabs[index];
        if shown && !seen {
            self.attention.unseen.insert(tab.id);
        }
        if !seen {
            tab.unread = true;
            cx.notify();
        }
        let (id, named) = (
            tab.id,
            tab.custom_title.clone().or_else(|| tab.name.clone()),
        );
        // As in Orca, the tray is marked whatever the switches of the notifications say.
        if !looking {
            self.tray_waits(cx);
        }
        let snoozed = self.thread_keeps_quiet(id, false);
        let off = !self.notifications.enabled || !self.notifications.kinds.terminal_bell || snoozed;
        let shown = in_shown && self.notifications.suppress_when_focused;
        // The mute of a bot or of a group holds its bells too, as Orca's mute of their workspace does.
        let of_muted = workspace.as_deref().is_some_and(|path| {
            self.bots
                .list
                .iter()
                .any(|b| b.home == path && b.settings.muted)
        }) || self.workspaces[at].tabs[index]
            .status_file
            .as_deref()
            .is_some_and(|file| self.muted_by_group(file));
        if off || shown || of_muted || self.muted(workspace.as_deref(), self.host_of(id), cx) {
            return;
        }
        let terminal = named.unwrap_or_else(|| {
            self.panes
                .get(&pane)
                .map_or_default(|pane| pane.view.read(cx).title().to_owned())
        });
        let (repository, name) = workspace
            .as_deref()
            .map_or((None, String::new()), |path| self.labels_of(path));
        let terminal = cut(&terminal, TITLE);
        let title = [&name, &terminal]
            .into_iter()
            .find(|label| !label.is_empty())
            .map_or_else(|| tr("workspace").to_owned(), |label| cut(label, TITLE));
        let title = trf("Bell in {}", &[&title]);
        let attention = tr("Attention requested").to_owned();
        let named_by = if terminal.is_empty() || terminal == name {
            attention
        } else {
            terminal
        };
        let body = match repository {
            Some(repository) => format!("{repository} · {named_by}"),
            None => named_by,
        };
        // As `terminal-bell-completion-arbitration.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
        // Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
        let of_agent = self.workspaces[at].tabs[index].status.is_some();
        let grace = if of_agent {
            BELL_GRACE_OF_AGENT
        } else {
            BELL_GRACE
        };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(grace).await;
            let _ = this.update_in(cx, |this, window, cx| {
                // What the agent came to is told first, and then the bell says nothing more.
                this.read_statuses(window, cx);
                let shown_at = workspace.as_deref();
                let now = Instant::now();
                if this.attention.burst.take(shown_at, id, false, now) {
                    this.show_notification(Some((id, Some(pane))), title, body, window, cx);
                }
            });
        })
        .detach();
    }

    // What is said of it follows `notification-test-delivery.ts` of Orca (https://github.com/stablyai/orca), commit
    // ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    pub(super) fn send_test_notification(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.notify();
        if !self.notifications.enabled {
            self.attention.tested = Some(("Notifications are disabled", None));
            return;
        }
        self.attention.tested = None;
        let title = tr("orcxide notifications are on").to_owned();
        let body = tr("This is a test notification from orcxide.").to_owned();
        let program = self.programs.notify.clone();
        let quiet = sounds::chosen(&self.notifications) != "system";
        let (delivered, delivery) = async_channel::bounded(1);
        thread::spawn(move || {
            let shown = delivered.clone();
            let came = notify(&program, &title, &body, quiet, move |_| {
                let _ = shown.try_send(true);
            });
            if let Err(error) = &came {
                eprintln!("orcxide: {}: {error}", program.display());
            }
            let _ = delivered.try_send(came.is_ok());
        });
        self.play_sound();
        cx.spawn_in(window, async move |this, cx| {
            let delivered = delivery.recv().await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.attention.tested = Some(if delivered {
                    ("Test notification sent", None)
                } else {
                    (
                        "System did not show the notification",
                        Some("Check your desktop notification settings for orcxide."),
                    )
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Show it, with its sound; a click on it leads to the tab, and to the pane of its split that is named.
    pub(super) fn show_notification(
        &mut self,
        of: Option<(Id, Option<Id>)>,
        title: String,
        body: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let looking = window.is_window_active();
        let announced = of.map(|(tab, _)| self.announce(tab, looking));
        let click = self.raise(title, body, announced);
        if let Some((tab, pane)) = of {
            cx.spawn_in(window, async move |this, cx| {
                if click.recv().await.is_ok() {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.show_agent(tab, pane, window, cx);
                    });
                }
            })
            .detach();
        }
    }

    /// Show a notification of the item `number` of the bot at `home`; a click on it opens the item.
    pub(super) fn notify_of_item(
        &mut self,
        number: u64,
        home: PathBuf,
        title: String,
        body: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let announced = self.handle();
        self.attention.announced.of_item(number, announced.clone());
        let click = self.raise(title, body, Some(announced));
        cx.spawn_in(window, async move |this, cx| {
            if click.recv().await.is_ok() {
                let _ = this.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.palette = None;
                    this.show_workspace(Some(home), window, cx);
                    this.open_asked_item(number, window, cx);
                });
            }
        })
        .detach();
    }

    /// Tell the owner that something of the bot `bot` could not finish, under its switch and mute, the switch of all
    /// notifications and the mute of its home; a click on it opens the Home Chat.
    // As `notifyBotCouldNotFinish` of Orca (https://github.com/stablyai/orca), commit ff0a65441, in
    // `src/main/bots/automations/bot-could-not-finish.ts`. Copyright (c) 2026 Lovecast Inc., MIT License: see
    // licenses/orca-MIT.txt.
    pub(super) fn tell_owner(
        &self,
        bot: &Bot,
        title: String,
        body: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let of = &bot.settings;
        if of.paused
            || of.muted
            || !of.notifications.could_not_finish
            || !self.notifications.enabled
            || self.muted(Some(&bot.home), None, cx)
        {
            return;
        }
        let click = self.raise(title, body, None);
        let folder = bot.folder.clone();
        cx.spawn_in(window, async move |this, cx| {
            if click.recv().await.is_ok() {
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(bot) = this.bots.list.iter().find(|bot| bot.folder == folder) else {
                        return;
                    };
                    let bot = bot.clone();
                    window.activate_window();
                    this.palette = None;
                    this.show_workspace(Some(bot.home.clone()), window, cx);
                    this.open_home_chat(&bot, window, cx);
                });
            }
        })
        .detach();
    }

    /// Hand a notification to the desktop, with its sound; what is received says that it was clicked.
    fn raise(
        &self,
        title: String,
        body: String,
        announced: Option<super::announced::Handle>,
    ) -> async_channel::Receiver<()> {
        let program = self.programs.notify.clone();
        let quiet = sounds::chosen(&self.notifications) != "system";
        let (clicked, click) = async_channel::bounded(1);
        // A thread of its own: it waits for as long as the notification is there.
        thread::spawn(move || {
            let numbered = |number| {
                if let Some(announced) = &announced {
                    announced.numbered(number);
                }
            };
            match notify(&program, &title, &body, quiet, numbered) {
                Ok(true) => drop(clicked.send_blocking(())),
                Ok(false) => {}
                Err(error) => eprintln!("orcxide: {}: {error}", program.display()),
            }
        });
        self.play_sound();
        click
    }

    fn play_sound(&self) {
        match self.sound_command() {
            Ok(Some((play, _))) => run(play),
            Ok(None) => {}
            Err(error) => eprintln!("orcxide: the sound of notifications: {error}"),
        }
    }

    /// The program that plays the chosen sound at its volume, and the file it plays; none for a sound that is left
    /// to the desktop, or for none.
    pub(super) fn sound_command(&self) -> io::Result<Option<(Command, PathBuf)>> {
        let Some(runtime) = orcxide_protocol::runtime_directory() else {
            return Ok(None);
        };
        let sound = sounds::file(&self.notifications, &runtime.path().join("sounds"))?;
        Ok(sound.map(|sound| {
            let volume = f32::from(self.notifications.sound_volume.min(100)) / 100.0;
            let mut play = Command::new(&self.programs.play);
            play.arg(format!("--volume={volume}")).arg(&sound);
            (play, sound)
        }))
    }

    /// Bring the window and the tab `id` to the front, when that tab is still there, and its pane `pane`.
    fn show_agent(
        &mut self,
        id: Id,
        pane: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        // As `notification-click-route.ts` of Orca does with the key of the pane.
        if let Some(pane) = pane
            && let Some(tab) = self.tab_mut()
            && tab.id == id
            && tab.layout.panes().contains(&pane)
        {
            tab.active = pane;
            self.focus_active(window, cx);
        }
    }

    /// The workspaces of this window with unread activity.
    fn unread_workspaces(&self) -> impl Iterator<Item = Option<PathBuf>> {
        let unread = self
            .workspaces
            .iter()
            .filter(|w| w.tabs.iter().any(|tab| tab.unread));
        unread.map(|w| w.path.clone())
    }

    /// How many workspaces have unread activity, in every window.
    pub(super) fn unread_everywhere(&self, cx: &gpui_kit::App) -> usize {
        let mut unread: HashSet<Option<PathBuf>> = self.unread_workspaces().collect();
        for other in self.other_windows(cx) {
            unread.extend(other.workbench.read(cx).unread_workspaces());
        }
        unread.len()
    }

    /// Tell the launcher how many workspaces have unread activity, when that is wanted.
    ///
    /// The main window counts for all of them.
    pub(super) fn count_unread(&mut self, cx: &mut Context<Self>) {
        if self.tell_main(Self::count_unread, cx) {
            return;
        }
        let count = if self.notifications.unread_badge == UnreadBadge::Count {
            self.unread_everywhere(cx)
        } else {
            0
        };
        self.programs.badge.show(count, None);
    }

    /// Whether nothing has been reported in `tab` for two hours; a tab that reports nowhere is not held to that.
    // As `agent-awake-status-lease.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c)
    // 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    fn silent(&self, tab: &Tab) -> bool {
        let panes = tab.layout.panes();
        let of_panes = panes
            .iter()
            .filter_map(|id| self.panes.get(id)?.status_file.as_deref());
        let written: Vec<_> = tab
            .status_file
            .as_deref()
            .into_iter()
            .chain(of_panes)
            .filter_map(|file| std::fs::metadata(file).and_then(|m| m.modified()).ok())
            .collect();
        !written.is_empty()
            && written
                .iter()
                .all(|at| at.elapsed().is_ok_and(|since| since > SILENT))
    }

    /// Hold the machine awake as the mode says, and the screen on with it when that is wanted.
    pub(super) fn keep_awake(&mut self) {
        let wanted = match self.notifications.keep_awake {
            KeepAwake::Off => false,
            KeepAwake::On => true,
            // A look around or a tidy-up of a bot works out of sight.
            KeepAwake::Auto => {
                !self.bots.looking.is_empty()
                    || self.bots.tidying.is_some()
                    || self
                        .workspaces
                        .iter()
                        .flat_map(|w| &w.tabs)
                        .any(|tab| tab.status == Some(Status::Working) && !self.silent(tab))
            }
        };
        hold(&mut self.attention.sleep, wanted, &self.programs.inhibit);
        let screen = wanted && self.notifications.keep_screen_on;
        hold(&mut self.attention.screen, screen, &self.programs.screen);
    }
}

/// Run `command` while something is wanted, and end it when it is not.
fn hold(held: &mut Option<Awake>, wanted: bool, command: &[String]) {
    if !wanted {
        *held = None;
    } else if held.is_none()
        && let Some((program, arguments)) = command.split_first()
    {
        *held = Command::new(program)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .map(Awake)
            .map_err(|error| eprintln!("orcxide: {program}: {error}"))
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BotSettings, KeepAwake, NotificationsConfig, Outcome, Status, notify, says, wants_the_user,
    };
    use crate::workbench::listing::Filter;
    use crate::workbench::tests::{with_bots, workbench};
    use gpui_kit::{AppContext as _, TestAppContext};
    use orcxide_core::BotNotifications;

    #[gpui_kit::test]
    fn the_mode_and_the_screen_say_what_is_held(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |workbench, _| {
                // `cat` stands in for the inhibitors.
                workbench.programs.inhibit = vec!["cat".to_owned()];
                workbench.programs.screen = vec!["cat".to_owned()];
                // Off unless chosen.
                workbench.keep_awake();
                assert!(workbench.attention.sleep.is_none());
                // On holds with nothing working; the screen only when asked for.
                let mut wanted = NotificationsConfig {
                    keep_awake: KeepAwake::On,
                    ..NotificationsConfig::default()
                };
                workbench.set_notifications(wanted.clone());
                assert!(
                    workbench.attention.sleep.is_some() && workbench.attention.screen.is_none()
                );
                wanted.keep_screen_on = true;
                workbench.set_notifications(wanted.clone());
                assert!(workbench.attention.screen.is_some());
                // With no agent at work, the mode of agents holds neither.
                wanted.keep_awake = KeepAwake::Auto;
                workbench.set_notifications(wanted.clone());
                assert!(
                    workbench.attention.sleep.is_none() && workbench.attention.screen.is_none()
                );
                // It holds exactly while one works.
                workbench.workspaces[0].tabs[0].status = Some(Status::Working);
                workbench.keep_awake();
                assert!(
                    workbench.attention.sleep.is_some() && workbench.attention.screen.is_some()
                );
                workbench.workspaces[0].tabs[0].status = Some(Status::Done);
                workbench.keep_awake();
                assert!(
                    workbench.attention.sleep.is_none() && workbench.attention.screen.is_none()
                );
                // With keep awake off, the switch of the screen has no effect.
                wanted.keep_awake = KeepAwake::Off;
                workbench.set_notifications(wanted);
                assert!(workbench.attention.screen.is_none());
            });
        });
    }

    #[gpui_kit::test]
    fn hidden_workspaces_and_muted_machines_say_nothing(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        let worktree = |path: &str| orcxide_core::Worktree {
            path: path.into(),
            branch: Some("b".to_owned()),
            bare: false,
            locked: false,
            missing: false,
        };
        let project = orcxide_core::Project {
            repository: orcxide_core::Repository {
                path: "/nowhere/main".into(),
                name: "main".to_owned(),
                folder: false,
                settings: orcxide_core::RepositorySettings::default(),
            },
            worktrees: vec![worktree("/nowhere/main"), worktree("/nowhere/other")],
            details: std::collections::BTreeMap::new(),
            problem: None,
            task_folders: std::collections::BTreeMap::default(),
        };
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                this.sidebar.projects = vec![project];
                let primary = std::path::Path::new("/nowhere/main");
                assert!(!this.muted(Some(primary), None, cx));
                this.kept
                    .view
                    .list
                    .filters
                    .toggle(Filter::HideDefaultBranch);
                assert!(this.muted(Some(primary), None, cx));
                assert!(!this.muted(Some(std::path::Path::new("/nowhere/other")), None, cx));
                // A project that is not listed is not muted by that.
                this.kept.view.list.filters.projects = vec!["/elsewhere".into()];
                assert!(!this.muted(Some(std::path::Path::new("/nowhere/other")), None, cx));
                this.notifications.sources.hidden_workspaces = true;
                assert!(!this.muted(Some(primary), None, cx));
                this.notifications.sources.muted_hosts = vec!["box".to_owned()];
                assert!(this.muted(None, Some("box"), cx));
                assert!(!this.muted(None, Some("other"), cx));
            });
        });
    }

    #[test]
    fn a_click_is_told_and_a_program_without_actions_still_notifies() {
        let root = std::env::temp_dir().join(format!("orcxide-notify-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("notify");
        let stand_in = |script: &str| crate::stand_in::write(&file, script);
        stand_in("#!/bin/sh\necho default\n");
        assert!(notify(&file, "a", "b", false, |_| {}).expect("run"));
        // Closed without a click.
        stand_in("#!/bin/sh\n");
        assert!(!notify(&file, "a", "b", false, |_| {}).expect("run"));
        let said = root.join("said");
        stand_in(&format!(
            "#!/bin/sh\ncase \"$2\" in --print*) exit 1;; esac\necho \"$*\" > {}\n",
            said.display()
        ));
        assert!(!notify(&file, "a", "b", false, |_| {}).expect("run"));
        let said = std::fs::read_to_string(said).expect("said");
        assert_eq!(said, "--app-name=orcxide -- a b\n");
        let said = root.join("quiet");
        stand_in(&format!("#!/bin/sh\necho \"$*\" > {}\n", said.display()));
        assert!(!notify(&file, "a", "b", true, |_| {}).expect("run"));
        let said = std::fs::read_to_string(said).expect("said");
        assert!(
            said.contains("--hint=boolean:suppress-sound:true"),
            "{said}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What the stand-in for `notify-send` was given, once it has so many lines.
    fn told(said: &std::path::Path, lines: usize) -> Vec<String> {
        let started = std::time::Instant::now();
        loop {
            let text = std::fs::read_to_string(said).unwrap_or_default();
            if text.lines().count() >= lines {
                return text.lines().map(ToOwned::to_owned).collect();
            }
            assert!(started.elapsed().as_secs() < 10, "no notification: {text}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[gpui_kit::test]
    fn a_turn_that_did_not_finish_is_not_told_as_finished(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-ending-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let said = root.join("said");
        let notify = root.join("notify");
        let script = format!("#!/bin/sh\necho \"$5|$6\" >> '{}'\n", said.display());
        crate::stand_in::write(&notify, &script);
        let status = root.join("a.status");
        let transcript = root.join("session.jsonl");
        let (view, cx) = workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.programs.notify = notify.clone();
                this.notifications.suppress_when_focused = false;
                let pane = this.workspaces[0].tabs[0].active;
                let shown = this.panes.get_mut(&pane).expect("pane");
                shown.status_file = Some(status.clone());
                let tab = &mut this.workspaces[0].tabs[0];
                tab.agent = Some("claude".to_owned());
                tab.name = Some("Claude".to_owned());
                tab.status_file = Some(status.clone());
                let hook = |event: &str, input: &str| {
                    crate::status::report_hook(&status, "claude", event, input).expect("hook");
                };
                hook("UserPromptSubmit", "{}");
                this.read_statuses(window, cx);
                hook("Stop", r#"{"is_interrupt": true}"#);
                this.read_statuses(window, cx);
                told(&said, 1);
                // As if the time of a burst had passed.
                this.attention.burst = super::Burst::default();
                // The limit that ended a turn is said, with when it resets.
                let record = r#"{"type":"assistant","isApiErrorMessage":true,"error":"rate_limit","timestamp":"t","message":{"content":[{"type":"text","text":"You've hit your limit"}]}}"#;
                std::fs::write(&transcript, record).expect("transcript");
                hook("UserPromptSubmit", "{}");
                this.read_statuses(window, cx);
                let input = serde_json::json!({
                    "error": "rate_limit",
                    "transcript_path": transcript,
                    "last_assistant_message": "You've hit your limit",
                });
                hook("StopFailure", &input.to_string());
                this.read_statuses(window, cx);
            });
        });
        let told = told(&said, 2);
        assert!(
            told[0].ends_with(" - Claude stopped|Claude stopped."),
            "{told:?}"
        );
        assert!(
            told[1].ends_with(" - Claude failed|Claude hit its usage limit."),
            "{told:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn bot_at(home: &std::path::Path) -> orcxide_core::Bot {
        orcxide_core::Bot {
            folder: "scout".to_owned(),
            home: home.to_owned(),
            name: "Scout".to_owned(),
            picture: None,
            settings: settings(),
        }
    }

    fn settings() -> BotSettings {
        BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        }
    }

    /// A project whose worktree `below` is nested under the one at `home`.
    fn nested(home: &std::path::Path, below: &std::path::Path) -> orcxide_core::Project {
        let worktree = |path: &std::path::Path| orcxide_core::Worktree {
            path: path.to_owned(),
            branch: Some("b".to_owned()),
            bare: false,
            locked: false,
            missing: false,
        };
        let details = orcxide_core::Details {
            parent: Some(home.to_owned()),
            ..orcxide_core::Details::default()
        };
        orcxide_core::Project {
            repository: orcxide_core::Repository {
                path: home.to_owned(),
                name: "main".to_owned(),
                folder: false,
                settings: orcxide_core::RepositorySettings::default(),
            },
            worktrees: vec![worktree(home), worktree(below)],
            details: std::collections::BTreeMap::from([(below.to_owned(), details)]),
            problem: None,
            task_folders: std::collections::BTreeMap::default(),
        }
    }

    #[gpui_kit::test]
    fn a_dispatched_worker_and_an_agent_of_a_bot_are_quiet(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-for-another-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let status = root.join("a.status");
        let state = |creator: &str| {
            let state = serde_json::json!({"dispatches": [{
                "id": "ctx_1", "status": "dispatched", "assignee_handle": "term_1", "creator": creator,
                "worker": {"status_file": status},
            }]});
            std::fs::write(root.join("orchestration-state.json"), state.to_string())
                .expect("write");
        };
        let (view, cx) = workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |this, _| {
                this.bots.automations = Some(crate::automations::Store::new(root.clone()));
                this.workspaces[0].tabs[0].status_file = Some(status.clone());
                let id = this.workspaces[0].tabs[0].id;
                let quiet =
                    |this: &crate::workbench::Workbench, news| this.for_another(id, None, news);
                // The user's own agent, and a coordinator that dispatched to itself.
                assert!(!quiet(this, Some(Status::Done)));
                state("term_1");
                assert!(!quiet(this, Some(Status::Done)));
                state("term_2");
                assert!(quiet(this, Some(Status::Done)));
                assert!(!quiet(this, Some(Status::Waiting)));

                // Below the home of a bot: a question and a bell are its bot's, a permission is the user's.
                let home = root.join("home");
                let below = root.join("below");
                this.bots.list = vec![bot_at(&home)];
                this.sidebar.projects = vec![nested(&home, &below)];
                let at = Some(below.as_path());
                std::fs::write(crate::status::question_file(&status), "{}").expect("question");
                assert!(this.for_another(id, at, Some(Status::Waiting)));
                assert!(this.for_another(id, at, None));
                std::fs::write(crate::status::permission_file(&status), "{}").expect("permission");
                assert!(!this.for_another(id, at, Some(Status::Waiting)));
                assert!(!this.for_another(id, at, None));
            });
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_burst_of_a_workspace_is_told_once() {
        let mut burst = super::Burst::default();
        let now = std::time::Instant::now();
        let (one, other) = (std::path::Path::new("/a"), std::path::Path::new("/b"));
        let later = |seconds| now + std::time::Duration::from_secs(seconds);
        // Two agents of a workspace finish one after the other.
        assert!(burst.take(Some(one), 1, false, now));
        assert!(!burst.take(Some(one), 2, false, later(1)));
        assert!(burst.take(Some(other), 3, false, later(1)));
        // One that waits for input is told of all the same, once.
        assert!(burst.take(Some(one), 2, true, later(2)));
        assert!(!burst.take(Some(one), 2, true, later(3)));
        // Its bell does not repeat it, and nor does the end of another turn.
        assert!(!burst.take(Some(one), 2, false, later(3)));
        assert!(burst.take(Some(one), 1, false, later(8)));
    }

    #[gpui_kit::test]
    fn another_tab_of_the_shown_workspace_is_quiet(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-quiet-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let said = root.join("said");
        let notify = root.join("notify");
        let script = format!("#!/bin/sh\necho \"$5|$6\" >> '{}'\n", said.display());
        crate::stand_in::write(&notify, &script);
        let status = root.join("a.status");
        let (view, cx) = workbench(cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.dispatch_action(crate::workbench::NewTab);
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.programs.notify = notify.clone();
                // The first tab, behind the new one.
                let pane = this.workspaces[0].tabs[0].active;
                this.panes.get_mut(&pane).expect("pane").status_file = Some(status.clone());
                for told in ["working", "done"] {
                    std::fs::write(&status, told).expect("status");
                    this.read_statuses(window, cx);
                }
                assert!(window.is_window_active());
                assert!(this.workspaces[0].tabs[0].unread);
                // Nothing was told, so the burst has not begun.
                assert!(
                    this.attention
                        .burst
                        .take(None, 0, false, std::time::Instant::now())
                );
                this.rung(pane, window, cx);
                assert!(!this.tray_marked());
            });
        });
        assert!(!said.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn what_was_seen_or_answered_is_taken_back(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-retire-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        // Each notification gets the next number, and stays up.
        let notify = root.join("notify");
        let script = format!(
            "#!/bin/sh\necho x >> '{0}/count'\nwc -l < '{0}/count'\n",
            root.display()
        );
        crate::stand_in::write(&notify, &script);
        let closed = root.join("closed");
        let close = root.join("close");
        let script = format!("#!/bin/sh\necho \"$1\" >> '{}'\n", closed.display());
        crate::stand_in::write(&close, &script);
        let (view, cx) = workbench(cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.dispatch_action(crate::workbench::NewTab);
        cx.run_until_parked();
        let status = [root.join("a.status"), root.join("b.status")];
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.programs.notify = notify.clone();
                this.programs.close = vec![close.to_string_lossy().into_owned()];
                this.notifications.suppress_when_focused = false;
                let pane = this.workspaces[0].tabs[0].active;
                this.panes.get_mut(&pane).expect("pane").status_file = Some(status[0].clone());
                for told in ["working", "done"] {
                    std::fs::write(&status[0], told).expect("status");
                    this.read_statuses(window, cx);
                }
                // Nothing of it has changed: it stays.
                this.read_statuses(window, cx);
                assert!(!closed.exists());
                // The user comes to the tab.
                this.show_tab(0, window, cx);
                this.read_statuses(window, cx);
            });
        });
        assert_eq!(told(&closed, 1), ["1"]);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                // One that waits for input, answered while the user looks on.
                this.attention.burst = super::Burst::default();
                for told in ["waiting", "working"] {
                    std::fs::write(&status[0], told).expect("status");
                    this.read_statuses(window, cx);
                }
            });
        });
        assert_eq!(told(&closed, 2), ["1", "2"]);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                // One whose tab is closed.
                this.attention.burst = super::Burst::default();
                std::fs::write(&status[0], "waiting").expect("status");
                this.read_statuses(window, cx);
                let pane = this.workspaces[0].tabs[0].active;
                this.close_pane(pane, window, cx);
                this.read_statuses(window, cx);
            });
        });
        assert_eq!(told(&closed, 3), ["1", "2", "3"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn each_kind_has_its_switch() {
        let mut of = NotificationsConfig::default();
        assert_eq!(wants_the_user(Status::Done, None, &of), Some("finished"));
        assert_eq!(wants_the_user(Status::Failed, None, &of), Some("failed"));
        assert_eq!(wants_the_user(Status::Working, None, &of), None);
        // A turn that did not finish is not told as finished.
        let failed = Some(Outcome::Failure { rate_limit: false });
        assert_eq!(wants_the_user(Status::Done, failed, &of), Some("failed"));
        let cancelled = Some(Outcome::Cancellation);
        assert_eq!(
            wants_the_user(Status::Done, cancelled, &of),
            Some("stopped")
        );
        of.kinds.agent_task_complete = false;
        assert_eq!(wants_the_user(Status::Done, cancelled, &of), None);
        assert_eq!(wants_the_user(Status::Done, None, &of), None);
        assert_eq!(
            wants_the_user(Status::Waiting, None, &of),
            Some("needs input")
        );
        of.kinds.agent_needs_input = false;
        assert_eq!(wants_the_user(Status::Waiting, None, &of), None);
    }

    #[test]
    fn the_switches_of_a_bot_choose_what_is_said() {
        let mut bot = settings();
        assert!(says(&bot, Status::Waiting) && says(&bot, Status::Done));
        assert!(says(&bot, Status::Failed));
        bot.notifications.task_complete = false;
        assert!(says(&bot, Status::Waiting) && !says(&bot, Status::Done));
        bot.muted = true;
        assert!(!says(&bot, Status::Waiting) && !says(&bot, Status::Failed));
    }
    #[gpui_kit::test]
    fn a_paused_bot_is_resumed_from_its_chat(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (view, cx, root) = with_bots("paused-banner", cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let store = this.bots.store.clone().expect("store");
                store.create("Scout", settings()).expect("made");
                this.read_bots();
                this.change_bot_settings("scout", |settings| settings.paused = true, cx);
                this.show_workspace(Some(root.join("bots/scout")), window, cx);
                let bot = this.bots.list[0].clone();
                this.open_home_chat(&bot, window, cx);
                let pane = this.active_pane().expect("pane");
                this.show_chat_of(pane, window, cx);
                assert!(!this.shown_chats().is_empty(), "no chat");
            });
        });
        let started = std::time::Instant::now();
        let at = loop {
            cx.run_until_parked();
            if let Some(at) = cx.debug_bounds("bot-resume") {
                break at.center();
            }
            assert!(started.elapsed().as_secs() < 10, "no banner");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        cx.simulate_click(at, gpui_kit::Modifiers::default());
        assert!(!cx.read_entity(&view, |this, _| this.bots.list[0].settings.paused));
        assert_eq!(cx.debug_bounds("bot-paused"), None);
    }

    #[gpui_kit::test]
    fn hooks_that_could_not_be_put_in_are_said_in_the_window(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (view, cx, _) = with_bots("hook-failures", cx);
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                let failures = this.hosts.hook_failures.clone();
                failures
                    .lock()
                    .expect("lock")
                    .push("claude: read only".to_owned());
                this.say_hook_failures(cx);
                assert_eq!(this.sidebar.problem(), Some("claude: read only"));
                assert!(failures.lock().expect("lock").is_empty());
                assert!(this.sidebar.retries_hooks());
                this.retry_hooks(cx);
                assert_eq!(this.sidebar.problem(), None);
                // A host says once what failed, until it is tried again.
                this.host_hooks_failed("box", true, "codex: read only");
                this.host_hooks_failed("box", true, "codex: read only");
                assert_eq!(failures.lock().expect("lock").len(), 1);
                this.say_hook_failures(cx);
                assert!(this.sidebar.retries_hooks());
                this.sidebar.report("something else".to_owned());
                assert!(!this.sidebar.retries_hooks());
            });
        });
    }

    #[gpui_kit::test]
    fn a_muted_bot_has_no_bell_and_no_notice_and_a_click_on_a_notice_opens_its_home(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let (view, cx, root) = with_bots("owner-notice", cx);
        let said = root.join("said");
        let notify = root.join("notify");
        // Clicked at once.
        let script = format!(
            "#!/bin/sh\necho \"$5|$6\" >> '{}'\necho default\n",
            said.display()
        );
        crate::stand_in::write(&notify, &script);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.programs.notify = notify.clone();
                let store = this.bots.store.clone().expect("store");
                store.create("Scout", settings()).expect("made");
                this.read_bots();
                let mut bot = this.bots.list[0].clone();
                // A bell in the home of a muted bot says nothing.
                this.workspaces[0].path = Some(bot.home.clone());
                this.bots.list[0].settings.muted = true;
                let pane = this.workspaces[0].tabs[0].active;
                this.rung(pane, window, cx);
                this.workspaces[0].path = None;
                // Nor does a notice of it, nor with all notifications off.
                bot.settings.muted = true;
                this.tell_owner(&bot, "a".to_owned(), "muted".to_owned(), window, cx);
                bot.settings.muted = false;
                this.notifications.enabled = false;
                this.tell_owner(&bot, "a".to_owned(), "off".to_owned(), window, cx);
                this.notifications.enabled = true;
                this.tell_owner(&bot, "a".to_owned(), "told".to_owned(), window, cx);
            });
        });
        assert_eq!(told(&said, 1), ["a|told"]);
        let home = root.join("bots/scout");
        let started = std::time::Instant::now();
        while cx.read_entity(&view, |this, _| {
            this.workspace().path.as_ref() != Some(&home)
        }) {
            assert!(started.elapsed().as_secs() < 10, "the click opens nothing");
            std::thread::sleep(std::time::Duration::from_millis(10));
            cx.run_until_parked();
        }
        let _ = std::fs::remove_dir_all(&root);
    }
    #[gpui_kit::test]
    fn a_finished_turn_is_told_in_place_of_the_bell_that_came_with_it(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-bell-turn-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let said = root.join("said");
        let notify = root.join("notify");
        let script = format!("#!/bin/sh\necho \"$5\" >> '{}'\n", said.display());
        crate::stand_in::write(&notify, &script);
        let status = root.join("a.status");
        let (view, cx) = workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.programs.notify = notify.clone();
                this.notifications.suppress_when_focused = false;
                let pane = this.workspaces[0].tabs[0].active;
                this.panes.get_mut(&pane).expect("pane").status_file = Some(status.clone());
                std::fs::write(&status, "working").expect("status");
                this.read_statuses(window, cx);
                // The bell comes before what the agent reports of its end is read.
                this.rung(pane, window, cx);
                std::fs::write(&status, "done").expect("status");
            });
        });
        cx.executor().advance_clock(super::BELL_GRACE_OF_AGENT);
        cx.run_until_parked();
        let told = told(&said, 1);
        assert!(told[0].ends_with("finished"), "{told:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
        let text = std::fs::read_to_string(&said).expect("said");
        assert_eq!(text.lines().count(), 1, "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn a_click_leads_to_the_pane_of_a_split_that_called(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        cx.dispatch_action(crate::workbench::SplitRight);
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let tab = &this.workspaces[0].tabs[0];
                let (id, panes) = (tab.id, tab.layout.panes());
                let other = *panes
                    .iter()
                    .find(|&&pane| pane != tab.active)
                    .expect("split");
                this.show_agent(id, Some(other), window, cx);
                assert_eq!(this.workspaces[0].tabs[0].active, other);
            });
        });
    }
    #[gpui_kit::test]
    fn what_comes_while_the_user_is_away_stays_unread_until_they_do_something(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = std::env::temp_dir().join(format!("orcxide-away-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let status = root.join("a.status");
        let (view, cx) = workbench(cx);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let pane = this.workspaces[0].tabs[0].active;
                this.panes.get_mut(&pane).expect("pane").status_file = Some(status.clone());
                let before = std::time::Instant::now().checked_sub(super::AWAY);
                this.attention.last_input = before;
                for told in ["working", "done"] {
                    std::fs::write(&status, told).expect("status");
                    this.read_statuses(window, cx);
                }
                assert!(this.workspaces[0].tabs[0].unread);
                this.attention.input();
                this.read_statuses(window, cx);
                assert!(!this.workspaces[0].tabs[0].unread);
            });
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn a_test_notification_says_whether_it_was_shown(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (view, cx) = workbench(cx);
        for (program, said) in [
            ("true", "Test notification sent"),
            ("false", "System did not show the notification"),
        ] {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.programs.notify = program.into();
                    this.send_test_notification(window, cx);
                });
            });
            let started = std::time::Instant::now();
            loop {
                cx.run_until_parked();
                let tested = cx.read_entity(&view, |this, _| this.attention.tested);
                if tested.is_some_and(|tested| tested.0 == said) {
                    break;
                }
                assert!(started.elapsed().as_secs() < 10, "{tested:?}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
    #[gpui_kit::test]
    fn a_silent_agent_lets_the_computer_sleep_and_a_bot_at_work_does_not(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("orcxide-silent-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("a.status");
        std::fs::write(&file, "working").expect("status");
        let old = std::time::SystemTime::now() - 2 * super::SILENT;
        let (view, cx) = workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |this, _| {
                this.programs.inhibit = vec!["cat".to_owned()];
                this.notifications.keep_awake = KeepAwake::Auto;
                let tab = &mut this.workspaces[0].tabs[0];
                tab.status = Some(Status::Working);
                tab.status_file = Some(file.clone());
                this.keep_awake();
                assert!(this.attention.sleep.is_some());
                let written = std::fs::File::options().write(true).open(&file);
                written.expect("open").set_modified(old).expect("aged");
                this.keep_awake();
                assert!(this.attention.sleep.is_none());
                this.bots.looking.insert("scout".to_owned());
                this.keep_awake();
                assert!(this.attention.sleep.is_some());
            });
        });
        let _ = std::fs::remove_dir_all(&root);
    }
}
