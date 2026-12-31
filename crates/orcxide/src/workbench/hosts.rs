//! What is on SSH hosts: the worktrees of the repositories there, and the agents and shells started there.

use gpui_kit::component::input::TextareaState;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Worktree, find_command, list_with};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use super::card::{Property, host_badge};
use super::sidebar::small;
use super::ssh_hosts::{HostDraft, HostForm, HostKey, HostView, Links, Tab};
use crate::host_hooks;
use crate::i18n::{tr, trf};
use crate::launch::{Launch, terminal_command};
use crate::layout::Id;
use crate::relay::{self, Relay};
use crate::remotes::{Over, Reach, Remote, clean};
use crate::saved::OnHost;
use crate::ssh_editor::{self, Refused};
use crate::ssh_target::SshTarget;
use crate::status::FILE_VARIABLE;
use crate::terminal_view::HostFiles;

/// Runs `ssh`, and offers to run it again when the connection is lost, which `ssh` tells with 255.
/// Before each connection, `$before` is run: it puts the relay on the host.
const RECONNECT: &str = r#"ssh=$1; before=$2; shift 2; while :; do [ -z "$before" ] || eval "$before"; "$ssh" -o ServerAliveInterval=15 -o ServerAliveCountMax=3 "$@"; code=$?; [ $code -eq 255 ] || exit $code; printf '\nThe connection was lost. Press Enter to connect again, or Ctrl+D to stop. '; read -r _ || exit $code; done"#;

/// The worktrees of each remote repository, or why they are not known.
pub(super) type Listed = Vec<(Remote, Result<Vec<Worktree>, String>)>;

/// What the window knows of SSH hosts.
#[derive(Default)]
pub(super) struct Hosts {
    /// The agents whose files of this computer could not be changed, until the window has said so.
    pub(super) hook_failures: Arc<Mutex<Vec<String>>>,
    /// What was already said of the hooks of hosts, so that another try does not say it again.
    pub(super) hooks_said: BTreeSet<String>,
    /// The Codex home whose hooks could not be trusted.
    pub(super) untrusted: Option<PathBuf>,
    /// The SSH hosts that were added.
    pub(super) targets: Vec<SshTarget>,
    /// What they told of their worktrees.
    pub(super) listed: Listed,
    /// The repositories that the projects, here and on hosts, are clones of.
    pub(super) clones: super::host_projects::Clones,
    pub(super) form: Option<HostForm>,
    /// What the workspaces on hosts were made for, by host and path.
    pub(super) kept_links: std::collections::BTreeMap<String, orcxide_core::Link>,
    /// The connections to the hosts.
    pub(super) links: Links,
    /// The files of hosts as they are edited.
    pub(super) drafts: BTreeMap<HostKey, HostDraft>,
    /// The messages of commits that are being written, for each workspace.
    pub(super) messages: BTreeMap<HostKey, Entity<TextareaState>>,
    /// What is copied to hosts to keep their terminals there.
    pub(super) relay: Option<Relay>,
    /// The workspace on a host whose files or changes are read.
    pub(super) view: Option<HostView>,
    /// The hosts whose agents were given their hooks, or are being given them.
    pub(super) hooked: BTreeMap<String, Hooked>,
    /// The agents with hooks that were not on this machine when the hooks were last put in.
    pub(super) missing_here: BTreeSet<&'static str>,
}

/// The last attempt to give the agents of a host their hooks.
#[derive(Debug, Clone)]
pub(super) struct Hooked {
    at: Instant,
    /// The settings it was made with: whether hooks are on, and the agents that are turned off.
    wanted: (bool, Vec<String>),
    pub(super) done: bool,
    /// The agents with hooks that were not found there then.
    pub(super) missing: BTreeSet<&'static str>,
}

/// How long after a failed attempt a host is asked again: the shared connection may wait for a password.
const HOOKS_AGAIN: Duration = Duration::from_secs(15);

/// The `ssh` of `arguments`, kept up in one terminal.
pub(super) fn kept_up(name: String, ssh: &Path, arguments: Vec<String>) -> Launch {
    let mut all = vec![
        "-c".to_owned(),
        RECONNECT.to_owned(),
        "orcxide".to_owned(),
        ssh.to_string_lossy().into_owned(),
        String::new(),
    ];
    all.extend(arguments);
    Launch {
        directory: None,
        id: None,
        key: None,
        name,
        program: "sh".into(),
        arguments: all,
        head: 0,
        environment: Vec::new(),
        mcp_servers: Vec::new(),
        prompt: None,
        host: None,
        custom: None,
    }
}

/// [`kept_up`] for the terminal of a host that was added, or of a remote repository.
pub(super) fn on_host(host: OnHost, name: String, ssh: &Path, arguments: Vec<String>) -> Launch {
    Launch {
        host: Some(host),
        custom: None,
        ..kept_up(name, ssh, arguments)
    }
}

impl Workbench {
    pub(super) fn ssh(&self) -> Option<PathBuf> {
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        find_command("ssh", &search)
    }

    pub fn set_relay(&mut self, relay: Option<Relay>) {
        self.hosts.relay = relay;
    }

    /// Have the terminal of `launch`, when it is one of a host, live in the relay of that host, in the session of
    /// `key` or in a new one.
    pub(super) fn keep_on_host(&mut self, launch: &mut Launch, key: Option<String>) {
        let number = self.next_id();
        // The connection of a terminal is shared with what asks the host, unless it forwards ports, which the
        // shared one would keep open.
        if let Some(place) = &launch.host
            && !launch.arguments.iter().any(|argument| argument == "-L")
            && (self.reach(&place.host).options.iter())
                .any(|option| option.starts_with("ControlPath="))
        {
            let shared = ["-o".to_owned(), "ControlMaster=auto".to_owned()];
            launch.arguments.splice(5..5, shared);
        }
        let Some(place) = &mut launch.host else {
            return;
        };
        // The script of `kept_up`: its name, `ssh`, what is run before, the arguments of `ssh`. The last of those is
        // the command of the host; a plain shell of it has none, and ends in the destination.
        let plain = place.directory.is_none();
        let command = if plain {
            if !launch.arguments.iter().any(|argument| argument == "-t") {
                launch.arguments.insert(5, "-t".to_owned());
            }
            r#"exec "${SHELL:-/bin/sh}" -l"#.to_owned()
        } else {
            launch.arguments.pop().unwrap_or_default()
        };
        let command = host_hooks::reporting(&command, place.agent.as_deref());
        let Some(relay) = &self.hosts.relay else {
            launch.arguments.push(command);
            return;
        };
        let key = key.unwrap_or_else(|| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            format!("{:x}-{number:x}", now.map_or(0, |since| since.as_nanos()))
        });
        let reach = self.reach(&place.host);
        let ssh = Path::new(&launch.arguments[3]);
        launch.arguments[4] = relay.deploy(&reach, ssh);
        launch
            .arguments
            .push(relay.keeping(&key, &launch.name, &command));
        place.session = Some(key);
    }

    /// What opens the terminal of `place` again that was called `name`, in the session it was in; nothing when the
    /// host is no longer listed.
    pub(super) fn again_on_host(&mut self, place: &OnHost, name: &str) -> Option<Launch> {
        let same =
            |other: &OnHost| (&other.host, &other.directory) == (&place.host, &place.directory);
        let mut offered = self.chores().into_iter();
        let found = offered.find(|l| l.host.as_ref().is_some_and(same) && l.name == name);
        // A shell of a worktree is not among what is offered: it is made as when it was first opened.
        let mut launch = found.or_else(|| {
            let directory = place.directory.as_ref()?;
            let remote = self.remotes.iter().find(|r| r.host == place.host)?;
            let there = Remote {
                repository: directory.clone(),
                ..remote.clone()
            };
            let reach = self.reach(&place.host);
            let place = OnHost {
                session: None,
                ..place.clone()
            };
            Some(on_host(
                place,
                name.to_owned(),
                &self.ssh()?,
                there.shell(&reach),
            ))
        })?;
        self.keep_on_host(&mut launch, place.session.clone());
        Some(launch)
    }

    /// What goes on with the conversation `session` of the agent of `place` there, which reports in `file`, and
    /// where on the host it is kept.
    pub(super) fn resumed_on_host(
        &mut self,
        place: &OnHost,
        session: &str,
        file: &Path,
    ) -> Option<(OnHost, SpawnOptions)> {
        let program = place.agent.as_deref()?;
        let mut launch = self.agent_on_host(place, program, session)?;
        self.keep_on_host(&mut launch, None);
        let mut options = terminal_command(
            &launch,
            &self.hook_program,
            Some(file),
            None,
            self.session_roots.as_ref(),
        );
        let file = file.to_string_lossy().into_owned();
        options.environment.push((FILE_VARIABLE.to_owned(), file));
        self.report_from(&mut options);
        self.refuse_pictures(&mut options);
        Some((launch.host?, options))
    }

    /// The session on its host of the terminal in `pane`, when it is the one of a tab.
    pub(super) fn session_of_pane(&self, pane: Id) -> Option<(Reach, String)> {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let place = tabs
            .find(|tab| tab.layout.panes().contains(&pane))?
            .host
            .as_ref()?;
        Some((self.reach(&place.host), place.session.clone()?))
    }

    /// Tell the terminals of hosts where they are, so that files given to them are copied there.
    pub(super) fn mark_host_panes(&self, cx: &mut Context<Self>) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        for (place, tab) in tabs.filter_map(|tab| Some((tab.host.as_ref()?, tab))) {
            let files = HostFiles {
                reach: self.reach(&place.host),
                ssh: ssh.clone(),
                directory: place.directory.clone(),
            };
            for pane in tab.layout.panes() {
                if let Some(pane) = self.panes.get(&pane) {
                    pane.view
                        .update(cx, |view, _| view.host = Some(files.clone()));
                }
            }
        }
    }

    /// The sessions of hosts whose tabs go when `panes` are closed.
    pub(super) fn sessions_in(&self, panes: &[Id]) -> Vec<(Reach, String)> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter(|tab| tab.layout.panes().iter().all(|pane| panes.contains(pane)))
            .filter_map(|tab| {
                let place = tab.host.as_ref()?;
                let reach = self.reach(&place.host);
                Some((reach, place.session.clone()?))
            })
            .collect()
    }

    /// End those sessions on their hosts: their terminals were closed here.
    pub(super) fn end_sessions(&self, sessions: Vec<(Reach, String)>) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        for (reach, key) in sessions {
            relay::end_aside(&reach, &ssh, &[key]);
        }
    }

    pub(super) fn hosts_of_tabs(&self) -> BTreeSet<String> {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter_map(|tab| Some(tab.host.as_ref()?.host.clone()))
            .collect()
    }

    /// Give the agents of the hosts that have a terminal open their hooks, or take them out, as the settings say.
    pub(super) fn hook_hosts(&mut self, cx: &Context<Self>) {
        // Only where the window also changes the files of the agents of this machine.
        if self.hook_places.is_none() {
            return;
        }
        let wanted = (self.agents.status_hooks, self.agents.without_hooks());
        // The terminals of the other windows are hooked from here too.
        let mut open = self.hosts_of_tabs();
        for other in self.other_windows(cx) {
            open.extend(other.workbench.read(cx).hosts_of_tabs());
        }
        let hosts: BTreeSet<String> = open
            .into_iter()
            .filter(|host| {
                self.hosts.hooked.get(host).is_none_or(|last| {
                    last.wanted != wanted || (!last.done && last.at.elapsed() >= HOOKS_AGAIN)
                })
            })
            .collect();
        for host in hosts {
            if let Some(hooking) = self.hook_host(host, cx) {
                hooking.detach();
            }
        }
    }

    /// Say in the window, once, what could not be done with the hooks of the agents of `host`.
    pub(super) fn host_hooks_failed(&mut self, host: &str, on: bool, error: &str) {
        eprintln!("orcxide: hooks on {host}: {error}");
        let what = format!("{host}: {error}");
        if !self.hosts.hooks_said.insert(what.clone()) {
            return;
        }
        let said = if on {
            trf("Couldn’t turn on live status for {}", &[&what])
        } else {
            trf("Couldn’t remove CLI hooks for {}", &[&what])
        };
        if let Ok(mut failures) = self.hosts.hook_failures.lock() {
            failures.push(said);
        }
    }

    /// Give the agents of `host` their hooks, or take them out, as the settings say now.
    pub(super) fn hook_host(&mut self, host: String, cx: &Context<Self>) -> Option<Task<()>> {
        // Only where the window also changes the files of the agents of this machine.
        self.hook_places.as_ref()?;
        let (ssh, staging) = (self.ssh()?, self.status_path()?);
        let wanted = (self.agents.status_hooks, self.agents.without_hooks());
        let last = self.hosts.hooked.get(&host);
        let attempt = Hooked {
            at: Instant::now(),
            wanted: wanted.clone(),
            done: false,
            missing: last.map_or_default(|last| last.missing.clone()),
        };
        self.hosts.hooked.insert(host.clone(), attempt);
        let reach = self.reach(&host);
        let (on, disabled) = wanted;
        let asked = cx.background_spawn(async move {
            host_hooks::install(&reach, &ssh, &staging, on, &disabled)
        });
        Some(cx.spawn(async move |this, cx| {
            let made = asked.await;
            let _ = this.update(cx, |this, _| match made {
                Ok(installed) => {
                    for error in installed.failed {
                        this.host_hooks_failed(&host, on, &error);
                    }
                    if let Some(last) = this.hosts.hooked.get_mut(&host) {
                        last.done = true;
                        last.missing = installed.missing;
                    }
                }
                Err(error) => this.host_hooks_failed(&host, on, &error),
            });
        }))
    }

    /// An agent on a host said an event through the terminal of `pane`.
    pub(super) fn told_hook(
        &mut self,
        pane: Id,
        said: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shown) = self.panes.get(&pane) else {
            return;
        };
        // Only the terminals of hosts speak this way.
        if shown.view.read(cx).host.is_none() {
            return;
        }
        let (Some(file), Some(mut heard)) = (shown.status_file.clone(), host_hooks::heard(said))
        else {
            return;
        };
        // The conversation is a file of the host: it is fetched, and never read where it says.
        let conversation = heard
            .payload
            .as_object_mut()
            .and_then(|payload| payload.remove("transcript_path"));
        if let Some(path) = conversation.as_ref().and_then(|path| path.as_str()) {
            self.told_conversation(pane, path, window, cx);
        }
        if let Some(shown) = self.panes.get_mut(&pane) {
            let event = heard.event.to_ascii_lowercase().replace('_', "");
            let ended = matches!(event.as_str(), "sessionend" | "onsessionend");
            let said = heard.payload.get("cwd").and_then(|cwd| cwd.as_str());
            let before = shown
                .typed_there
                .take()
                .filter(|(agent, _)| *agent == heard.agent)
                .and_then(|(_, directory)| directory);
            let child = heard.payload.get("agent_id").is_some();
            let directory = said.filter(|_| !child).map(PathBuf::from).or(before);
            shown.typed_there = (!ended).then_some((heard.agent, directory));
        }
        let payload = heard.payload.to_string();
        match crate::status::report_hook(&file, heard.agent, &heard.event, &payload) {
            Ok(()) => self.read_statuses(window, cx),
            Err(error) => eprintln!("orcxide: {error}"),
        }
    }

    /// Ask the hosts for their worktrees, aside.
    pub(super) fn read_hosts(&self, window: &Window, cx: &Context<Self>) {
        let Some(ssh) = self.ssh().filter(|_| !self.remotes.is_empty()) else {
            return;
        };
        let remotes: Vec<(Remote, Reach)> = self
            .remotes
            .iter()
            .map(|remote| (remote.clone(), self.reach(&remote.host)))
            .collect();
        let here = self.project_paths();
        let asked = cx.background_spawn(async move {
            let mut clones = super::host_projects::Clones::default();
            clones.read_here(here);
            let listed = remotes
                .into_iter()
                .map(|(remote, reach)| {
                    let git = Over {
                        reach,
                        ssh: ssh.clone(),
                    };
                    let listed = list_with(&git, &remote.repository)
                        .map_err(|error| clean(&error.to_string()));
                    clones.read_there(&git, &remote);
                    (remote, listed)
                })
                .collect();
            (listed, clones)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (listed, clones): (Listed, _) = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.hosts.listed = listed;
                this.hosts.clones = clones;
                this.read_kept_host_links();
                cx.notify();
            });
        })
        .detach();
    }

    /// A shell in the worktree `path` of a remote repository.
    pub(super) fn open_on_host(
        &mut self,
        remote: &Remote,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        let there = Remote {
            repository: path.into(),
            ..remote.clone()
        };
        let name = format!("{}:{}", remote.host, clean(&path.to_string_lossy()));
        let reach = self.reach(&remote.host);
        let place = OnHost {
            host: remote.host.clone(),
            directory: Some(there.repository.clone()),
            session: None,
            agent: None,
        };
        let launch = on_host(place, name, &ssh, there.shell(&reach));
        self.start_agent(launch, window, cx);
    }

    /// The hosts that were added, and the repositories on hosts with their worktrees, under the projects of the
    /// sidebar.
    pub(super) fn host_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        if self.hosts.targets.is_empty() && self.remotes.is_empty() {
            return Vec::new();
        }
        let mut rows = vec![Self::hosts_heading(cx)];
        rows.extend(
            self.hosts
                .targets
                .iter()
                .enumerate()
                .map(|(number, target)| Self::host_row(number, target, cx)),
        );
        // Those of a project that is listed here stand under it.
        let by_project = self.listed_by_project(cx);
        for (number, remote) in self.remotes.iter().enumerate() {
            let project = self.project_of_remote(remote);
            if by_project && project.is_some()
                || project.is_some_and(|project| !self.lists_project(project))
            {
                continue;
            }
            rows.extend(self.remote_rows(number, remote, cx));
        }
        rows
    }

    /// The heading of a repository on a host, and its worktrees.
    pub(super) fn remote_rows(
        &self,
        number: usize,
        remote: &Remote,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let mut rows = vec![Self::host_project_row(number, remote, cx)];
        let note = |text: SharedString| {
            div()
                .px_4()
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let listed = self.hosts.listed.iter().find(|(asked, _)| asked == remote);
        match listed.map(|(_, listed)| listed) {
            None => rows.push(note(tr("Working…").into())),
            Some(Err(error)) => rows.push(note(error.clone().into())),
            Some(Ok(worktrees)) => {
                for (place, worktree) in worktrees.iter().enumerate() {
                    rows.push(self.host_worktree_row(number, place, remote, worktree, cx));
                }
            }
        }
        rows
    }

    /// The editors of the "Open in" menu that can connect to a host by themselves, for the directory `path` of the
    /// host named `host`.
    fn host_editor_menu(
        workbench: &WeakEntity<Self>,
        host: &str,
        path: &Path,
        mut menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        for (label, command) in this.read(cx).host_editors() {
            let (workbench, host, path) = (workbench.clone(), host.to_owned(), path.to_owned());
            let label = trf("Open in {}", &[&label]);
            let item = PopupMenuItem::new(label);
            menu = menu.item(item.on_click(move |_, _, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    this.open_on_host_in(&command, &host, &path, cx);
                });
            }));
        }
        menu
    }

    /// The editors that can be given a host, by the name of the menu and the command.
    pub(super) fn host_editors(&self) -> Vec<(String, String)> {
        let apps = self.prefs.open_in.iter();
        apps.filter(|app| ssh_editor::kind(&app.command).is_some())
            .map(|app| (app.label.clone(), app.command.clone()))
            .collect()
    }

    /// Open the directory `path` of the host named `host` with the editor `command`.
    pub(super) fn open_on_host_in(
        &mut self,
        command: &str,
        host: &str,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = ssh_editor::kind(command) else {
            return;
        };
        // A host that was not added is a name of the configuration of `ssh`.
        let target = self.hosts.targets.iter().find(|t| t.label == host);
        let target = target.cloned().unwrap_or_else(|| SshTarget {
            label: host.to_owned(),
            host: host.to_owned(),
            port: 22,
            ..SshTarget::default()
        });
        match ssh_editor::arguments(kind, &target, &path.to_string_lossy()) {
            Ok(arguments) => {
                let mut words: Vec<String> =
                    command.split_whitespace().map(str::to_owned).collect();
                words.extend(arguments);
                self.run_outside_as(&words, cx);
            }
            Err(Refused::AliasRequired) => {
                self.sidebar.report(trf(
                    "This editor needs an SSH config alias for this host. Add a Host alias for {}:{} to your local SSH config, reconnect the workspace, then try again.",
                    &[&target.host, &target.port.to_string()],
                ));
                cx.notify();
            }
            Err(Refused::Invalid) => {
                self.sidebar.report(
                    tr("SSH host configuration is incomplete. Edit or reconnect the SSH host, then try again.")
                        .to_owned(),
                );
                cx.notify();
            }
        }
    }

    /// A worktree on a host: a press opens a shell in it. All but the first, the repository itself, can be removed.
    fn host_worktree_row(
        &self,
        number: usize,
        place: usize,
        remote: &Remote,
        worktree: &Worktree,
        cx: &Context<Self>,
    ) -> AnyElement {
        let path = worktree.path.to_string_lossy();
        let label = clean(worktree.branch.as_deref().unwrap_or(&path));
        let (remote, path) = (remote.clone(), worktree.path.clone());
        let at = number * 1000 + place;
        let view = |id: &'static str, icon, tab: Tab| {
            let (remote, path) = (remote.clone(), path.clone());
            let name = match tab {
                Tab::Files => "host-worktree-files",
                Tab::Changes => "host-worktree-changes",
            };
            small((id, at), icon)
                .debug_selector(move || format!("{name}-{number}-{place}"))
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_host_view(remote.clone(), path.clone(), tab, window, cx);
                }))
        };
        let (menu_host, menu_path) = (remote.host.clone(), path.clone());
        let (page_host, page_path) = (menu_host.clone(), menu_path.clone());
        let files = view("host-worktree-files", IconName::Folder, Tab::Files);
        let changes = view("host-worktree-changes", IconName::GitBranch, Tab::Changes);
        let removal = (place > 0).then(|| {
            let (remote, path) = (remote.clone(), path.clone());
            small(("host-worktree-remove", at), IconName::X)
                .debug_selector(move || format!("host-worktree-remove-{number}-{place}"))
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.ask_host_worktree_removal(remote.clone(), path.clone(), window, cx);
                }))
        });
        let row = div()
            .id(("host-worktree", at))
            .debug_selector(move || format!("host-worktree-{number}-{place}"))
            .flex()
            .items_center()
            .gap_1()
            .mx_2()
            .px_2()
            .py_1()
            .rounded_lg()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(div().flex_1().truncate().child(label))
            .children(self.host_link_badge((number, place), &remote.host, &path, cx))
            .children(self.kept.view.cards.shows(Property::Host).then(|| {
                let selector = format!("host-badge-{number}-{place}");
                host_badge(selector, clean(&remote.host).into(), cx)
            }))
            .child(files)
            .child(changes)
            .children(removal)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_on_host(&remote, &path, window, cx);
            }));
        Self::takes_pages_on_host(row, page_host, page_path, cx)
            .context_menu({
                let workbench = cx.weak_entity();
                let (host, path) = (menu_host, menu_path);
                move |menu, _, cx| Self::host_editor_menu(&workbench, &host, &path, menu, cx)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::kept_up;

    use std::process::Command;

    #[test]
    fn a_lost_connection_is_offered_again_and_a_closed_one_is_not() {
        let root = std::env::temp_dir().join(format!("orcxide-hosts-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // Loses the connection the first time.
        let ssh = root.join("ssh");
        let script = format!(
            "#!/bin/sh\necho ran >> {0}/runs; [ $(wc -l < {0}/runs) -gt 1 ] && exit 3; exit 255\n",
            root.display()
        );
        crate::stand_in::write(&ssh, &script);
        let launch = kept_up("x".to_owned(), &ssh, Vec::new());
        let run = |answers: &str| {
            let _ = std::fs::remove_file(root.join("runs"));
            let mut child = Command::new(&launch.program)
                .args(&launch.arguments)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), answers.as_bytes())
                .unwrap();
            let code = child.wait().unwrap().code();
            let runs = std::fs::read_to_string(root.join("runs")).unwrap();
            (code, runs.lines().count())
        };
        assert_eq!(run("\n"), (Some(3), 2));
        assert_eq!(run(""), (Some(255), 1));
        let _ = std::fs::remove_dir_all(&root);
    }
}
