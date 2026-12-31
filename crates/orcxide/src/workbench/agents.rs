//! Starting an agent in a tab.

use crate::custom_agents::StatusPreset;
use crate::i18n::{tr, trf};
use crate::launch::permissions_of;
use crate::remotes::Remote;
use crate::said::first_request;
use crate::saved::OnHost;
use crate::tab_title::tab_title;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::Bot;
use orcxide_core::{
    AGENTS, Limit, Roots, add_resume_arguments, claude_limits, find_command, ssh_hosts,
};
use orcxide_terminal::SpawnOptions;

use super::bot_tidy::TIDY_EVERY_TICKS;
use super::hosts::on_host;
use super::presence::speaking;
use super::side::Side;
use super::{Id, Tab, Workbench, bots, presence};
use crate::config::{AgentsConfig, Surface};
use crate::config::{disabled_agent, history_places};
use crate::host_hooks::arguments as hooks;
use crate::launch::{
    Launch, for_bot, for_new_session, grant_secrets, launches_of, terminal_command,
};
use crate::said::Said;
use crate::status::{FILE_VARIABLE, Status, keep_session, limits_file};

/// Every this many seconds the repositories are read again.
const REREAD: u32 = 5;
/// Every this many seconds the SSH hosts are asked for their worktrees.
const ASK_HOSTS: u32 = 60;

/// The tab, the agent and the workspace that have something to say, what it came to and what it said last.
type Call = (
    Id,
    String,
    Option<PathBuf>,
    (Status, Option<PathBuf>),
    Option<Said>,
);

/// The place of a terminal that starts in the repository itself.
fn in_repository(remote: &Remote) -> OnHost {
    OnHost {
        host: remote.host.clone(),
        directory: Some(remote.repository.clone()),
        session: None,
        agent: None,
    }
}

impl AgentsConfig {
    /// Take over what may be changed while the window runs.
    pub(super) fn follow(&mut self, config: &Self) {
        self.permissions = config.permissions;
        self.default.clone_from(&config.default);
        self.default_surface = config.default_surface;
        self.trust_folders = config.trust_folders;
        self.codex_own_server = config.codex_own_server;
        self.codex_share_history = config.codex_share_history;
        self.codex_shared_server_warning = config.codex_shared_server_warning;
        self.name_tabs = config.name_tabs;
        self.disabled.clone_from(&config.disabled);
        self.status_hooks_off.clone_from(&config.status_hooks_off);
        self.auto_switch = config.auto_switch;
        self.auto_switch_off.clone_from(&config.auto_switch_off);
        self.claude_running_sessions
            .clone_from(&config.claude_running_sessions);
        self.settings.clone_from(&config.settings);
        self.custom.clone_from(&config.custom);
        self.acp.clone_from(&config.acp);
    }
}

/// Name the tab after what its agent was first asked: once, and never over a name of the user.
fn name_tab(titles: &mut HashMap<Id, String>, tab: &Tab, file: Option<&Path>) -> bool {
    if tab.custom_title.is_some() || titles.contains_key(&tab.id) {
        return false;
    }
    let prompt = file.and_then(first_request);
    let Some(title) = prompt.and_then(|prompt| tab_title(&prompt)) else {
        return false;
    };
    titles.insert(tab.id, title);
    true
}

/// Keep that the terminal reporting in `file` was looked at, if one was.
fn note_seen(file: Option<&Path>) {
    let Some(file) = file else {
        return;
    };
    let looked = file.with_extension("seen");
    if !looked.exists() {
        let _ = fs::write(looked, "");
    }
}

/// A bot that ends a turn with only the quiet marker has nothing to tell.
fn quiet_bot(bots: &[Bot], path: Option<&Path>, status: Status, said: Option<&Said>) -> bool {
    let home = path.is_some_and(|path| bots.iter().any(|bot| bot.home == path));
    home && status == Status::Done && said.is_some_and(Said::quiet)
}

/// What the agent of `tab` is called in a notification.
fn called(tab: &Tab, typed: Option<&'static str>) -> String {
    let typed = || typed.map(presence::name_of);
    let name = tab.name.clone().or_else(typed);
    name.unwrap_or_else(|| tr("An agent").to_owned())
}

/// The limits of usage that the agent of `tab` told its status line, when it did.
fn told_limits(tab: &Tab) -> Option<(String, Vec<Limit>)> {
    let (agent, file) = (tab.agent.as_ref()?, tab.status_file.as_ref()?);
    let found = claude_limits(&fs::read_to_string(limits_file(file)).ok()?);
    (!found.is_empty()).then(|| (agent.clone(), found))
}

/// Keep where an agent came to rest, and whose turn ended.
fn note_rest(
    found: Option<Status>,
    workspace: Option<&Path>,
    tab: &Tab,
    spoke: Option<&PathBuf>,
    rested: &mut Vec<PathBuf>,
    ended: &mut Vec<PathBuf>,
) {
    if !matches!(found, Some(Status::Working | Status::Running)) {
        rested.extend(workspace.map(Path::to_path_buf));
    }
    if !matches!(found, Some(Status::Working | Status::Waiting)) {
        ended.extend(spoke.or(tab.status_file.as_ref()).cloned());
    }
}

fn says_done(file: Option<&Path>) -> bool {
    file.is_some_and(|f| fs::read_to_string(f).is_ok_and(|t| t.trim() == "done"))
}

/// Mark read what came while the user was away, now that they see it.
fn seen_at_last(unseen: &mut HashSet<Id>, tab: &mut Tab, seen: bool) -> bool {
    let read = seen && unseen.remove(&tab.id);
    if read {
        tab.unread = false;
    }
    read
}

impl Workbench {
    /// The name under which the agent of a new workspace is offered: the chosen one where it is installed, and
    /// else the first of Orca's order; nothing for a blank terminal.
    pub(super) fn default_agent_name(&self) -> Option<String> {
        let id = self.agents.default.as_str();
        if id == "blank" {
            return None;
        }
        let launches = self.launches();
        let named = |id: &str| launches.iter().find(|l| l.id == Some(id));
        let launch = named(id).or_else(|| AGENTS.iter().find_map(|agent| named(agent.id)))?;
        Some(launch.name.clone())
    }

    /// Show the agent that was just started as a chat, when that is where new agents open.
    pub(super) fn open_as_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.tab().and_then(Self::chat_agent).unwrap_or_default();
        let shows = self.tab().is_some_and(Self::can_chat);
        if self.agents.surface_of(&agent) != Surface::Chat || !shows {
            return;
        }
        if let Some(pane) = self.active_pane() {
            self.show_chat_of(pane, window, cx);
        }
    }

    pub fn set_agents(&mut self, agents: AgentsConfig) {
        self.hibernation.after = agents
            .hibernates()
            .then(|| Duration::from_secs(u64::from(agents.idle_minutes()) * 60));
        self.agents = agents;
        self.install_hooks();
    }

    /// Put the hooks of the installed agents into their settings, or take them out, as the setting says.
    pub(super) fn install_hooks(&mut self) {
        let Some(places) = self.hook_places.clone() else {
            return;
        };
        self.note_missing_agents();
        let search = self.hook_search_path();
        let on = self.agents.status_hooks;
        let pi_like: Vec<Option<String>> = self
            .agents
            .custom
            .iter()
            .filter(|agent| agent.status == StatusPreset::PiExtension)
            .map(|agent| agent.env.get("PI_CODING_AGENT_DIR").cloned())
            .collect();
        let disabled = self.agents.without_hooks();
        let failures = Arc::clone(&self.hosts.hook_failures);
        std::thread::spawn(move || {
            let mut failed = crate::agent_hooks::install(&places, &search, on, &disabled);
            failed.extend(crate::agent_hooks::custom_pi(&places, &pi_like, on));
            let said = failed.into_iter().map(|error| {
                if on {
                    trf("Couldn’t turn on live status for {}", &[&error])
                } else {
                    trf("Couldn’t remove CLI hooks for {}", &[&error])
                }
            });
            if let Ok(mut failures) = failures.lock() {
                failures.extend(said);
            }
        });
    }

    /// Where the agents that are given hooks are looked for.
    pub(super) fn hook_search_path(&self) -> OsString {
        self.agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default()
    }

    /// The installed agents and the commands of the user.
    pub(super) fn launches(&self) -> Vec<Launch> {
        launches_of(&self.agents, &self.agent_search_path())
    }

    /// Where the agents that can be started are looked for.
    pub(super) fn agent_search_path(&self) -> OsString {
        self.agent_path
            .clone()
            // A test never starts an agent of the machine it runs on.
            .or_else(|| std::env::var_os("PATH").filter(|_| !cfg!(test)))
            .unwrap_or_default()
    }

    /// Updating the installed agents, installing the others, and the SSH hosts, as offered after the agents.
    pub(super) fn chores(&self) -> Vec<Launch> {
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let chore = |name: String, program: PathBuf, arguments: Vec<String>| Launch {
            directory: None,
            id: None,
            key: None,
            name,
            program,
            arguments,
            head: 0,
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        };
        let enabled = || AGENTS.iter().filter(|a| self.agents.enabled(a.id));
        let updates = enabled().filter_map(|agent| {
            let program = agent.installed(&search)?;
            let arguments = agent.update_arguments()?.iter().map(ToString::to_string);
            Some(chore(
                trf("Update {}", &[agent.name]),
                program,
                arguments.collect(),
            ))
        });
        let installs = enabled().filter_map(|agent| {
            if agent.installed(&search).is_some() {
                return None;
            }
            let command = agent.install_command()?;
            Some(chore(
                // The whole line is shown: choosing it runs it.
                trf("Install {}: {}", &[agent.name, command]),
                "sh".into(),
                vec!["-c".to_owned(), command.to_owned()],
            ))
        });
        // The hosts of `~/.ssh/config`, and those that were added.
        let added = self.hosts.targets.iter().map(|target| target.label.clone());
        let configured = self.ssh_home.iter().flat_map(|home| ssh_hosts(home));
        let configured =
            configured.filter(|host| self.hosts.targets.iter().all(|t| &t.label != host));
        let ssh = find_command("ssh", &search);
        let terminals = added.chain(configured).filter_map(|host| {
            let reach = self.reach(&host);
            let mut arguments = reach.options;
            arguments.extend(["--".to_owned(), reach.destination]);
            let name = format!("SSH: {host}");
            let place = OnHost {
                host,
                directory: None,
                session: None,
                agent: None,
            };
            Some(on_host(place, name, ssh.as_ref()?, arguments))
        });
        let repositories = self.remotes.iter().filter_map(|remote| {
            let forwarded = if remote.forward.is_empty() {
                String::new()
            } else {
                format!(" (forwards {:?})", remote.forward)
            };
            let name = format!(
                "SSH: {}:{}{forwarded}",
                remote.host,
                remote.repository.display()
            );
            let shell = remote.shell(&self.reach(&remote.host));
            Some(on_host(in_repository(remote), name, ssh.as_ref()?, shell))
        });
        let agents = self.remotes.iter().flat_map(|remote| {
            let ssh = ssh.clone();
            let reach = self.reach(&remote.host);
            ["claude", "codex"].into_iter().filter_map(move |program| {
                let name = format!(
                    "SSH: {program} on {}:{}",
                    remote.host,
                    remote.repository.display()
                );
                let arguments =
                    remote.agent(&reach, program, &self.permitted(program), &hooks(program));
                let place = OnHost {
                    agent: Some(program.to_owned()),
                    ..in_repository(remote)
                };
                Some(on_host(place, name, ssh.as_ref()?, arguments))
            })
        });
        let chores = updates.chain(installs).chain(terminals);
        chores.chain(repositories).chain(agents).collect()
    }

    /// The flags of what `program` of a host may do without asking.
    pub(in crate::workbench) fn permitted(&self, program: &str) -> Vec<String> {
        AGENTS
            .iter()
            .find(|agent| agent.id == program)
            .map_or_default(|agent| {
                let permissions = permissions_of(&self.agents, agent, &[]);
                agent.launch(permissions).0
            })
    }

    /// What starts `program` of the host of `place` on the conversation `session`.
    pub(super) fn agent_on_host(
        &self,
        place: &OnHost,
        program: &str,
        session: &str,
    ) -> Option<Launch> {
        let directory = place.directory.clone()?;
        let remote = self.remotes.iter().find(|r| r.host == place.host)?;
        let there = Remote {
            repository: directory,
            ..remote.clone()
        };
        let reach = self.reach(&place.host);
        let mut arguments = hooks(program);
        add_resume_arguments(&mut arguments, program, session);
        let arguments = there.agent(&reach, program, &self.permitted(program), &arguments);
        let name = format!(
            "SSH: {program} on {}:{}",
            there.host,
            there.repository.display()
        );
        let ssh = find_command("ssh", &self.agent_search_path())?;
        let place = OnHost {
            session: None,
            ..place.clone()
        };
        Some(on_host(place, name, &ssh, arguments))
    }

    /// Continue a past conversation, where it was held.
    pub(super) fn resume(
        &mut self,
        agent: &str,
        session: &str,
        directory: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.resume_with(agent, session, directory, None, window, cx)
    }

    /// Continue a past conversation with `prompt` as its next message.
    pub(super) fn resume_with(
        &mut self,
        agent: &str,
        session: &str,
        directory: Option<PathBuf>,
        prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let launches = self.launches();
        let keyed = |key: &str| launches.iter().find(|l| l.key.as_deref() == Some(key));
        // OpenCode 2 is mostly installed under the name of OpenCode.
        let found = keyed(agent).or_else(|| {
            keyed("opencode").filter(|l| agent == "opencode2" && crate::opencode::is_2(&l.program))
        });
        let Some(mut launch) = found.cloned() else {
            let why = if self.agents.enabled(agent) {
                trf("{} is not installed", &[agent])
            } else {
                disabled_agent(agent)
            };
            self.sidebar.report(why);
            cx.notify();
            return false;
        };
        crate::acp::resume_in(
            &mut launch,
            &self.agents,
            &self.hook_program,
            agent,
            session,
        );
        launch.prompt = prompt.or(launch.prompt);
        if let Some(directory) = directory.filter(|d| d.is_dir()) {
            self.show_holder(&directory, window, cx);
            launch.directory = Some(directory);
        }
        self.start_launch(launch, true, window, cx);
        // Which conversation it goes on with is known before the agent says so.
        if let Some(file) = self.tab().and_then(|tab| tab.status_file.as_deref()) {
            let base = agent.split(':').next().unwrap_or(agent);
            let _ = keep_session(file, base, session);
        }
        true
    }

    /// Show the workspace that holds `directory`, when one is listed.
    pub(super) fn show_holder(
        &mut self,
        directory: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let holder = self
            .sidebar
            .worktree_paths()
            .into_iter()
            .chain(self.bots.list.iter().map(|bot| bot.home.clone()))
            .filter(|path| directory.starts_with(path))
            .max_by_key(|path| path.as_os_str().len());
        if let Some(path) = holder {
            self.show_workspace(Some(path), window, cx);
        }
    }

    /// Continue a conversation that was put to sleep.
    pub(super) fn wake(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asleep) = self.workspace().asleep.get(index).cloned() else {
            return;
        };
        let at = self.active;
        if self.resume(&asleep.agent, &asleep.session, asleep.directory, window, cx) {
            self.workspaces[at].asleep.remove(index);
            self.remember();
        }
    }

    /// Where sessions are read: the usual places, and the directory of each account.
    pub(super) fn session_places(&self) -> Vec<(Option<String>, Roots)> {
        history_places(self.session_roots.clone(), &self.agents.accounts)
    }

    pub(super) fn start_agent(
        &mut self,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_launch(launch, false, window, cx);
    }

    pub(super) fn start_launch(
        &mut self,
        launch: Launch,
        resumed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_launch_with(launch, resumed, None, window, cx);
    }

    /// Start `launch`; a new session with what `chosen` says in place of the settings, when this start has its own.
    pub(super) fn start_launch_with(
        &mut self,
        launch: Launch,
        resumed: bool,
        chosen: Option<&AgentsConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_when_hooked(launch, resumed, chosen, window, cx);
    }

    /// [`Self::start_launch_with`], once nothing is left to wait for.
    pub(super) fn start_launch_now(
        &mut self,
        mut launch: Launch,
        resumed: bool,
        chosen: Option<&AgentsConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Before the hooks, which are written over the settings that are copied.
        self.share_before_start(&launch);
        self.hooks_before_start(&mut launch);
        // Every chat in the home of a bot is told who it is and what it remembers.
        let bot = self.bot_of(launch.directory.as_deref());
        self.told_by_bot(&mut launch, bot.as_ref(), resumed);
        // After the bot has seen which agent it is.
        if !resumed {
            for_new_session(&mut launch, chosen.unwrap_or(&self.agents));
        }
        if !resumed {
            let agents = chosen.unwrap_or(&self.agents);
            if bot.is_none() {
                crate::acp::into_chat(&mut launch, agents, &self.hook_program);
            } else {
                // The client of the Agent Client Protocol has no place for the preamble, the permissions and the
                // servers of a bot yet.
                crate::structured::into_chat(&mut launch, agents, &self.hook_program);
            }
        }
        let over_protocol = crate::acp::is_chat(&launch);
        let structured = crate::structured::is_chat(&launch);
        self.keep_on_host(&mut launch, None);
        let workspace = self.workspace().path.as_deref();
        let directory = workspace.map(|path| self.start_directory(path));
        if !resumed {
            self.trust_folder(&launch, directory.as_deref());
        }
        self.trust_hooks(&launch);
        let (mut options, status) = self.launch_options(&launch, directory, cx);
        let after = self.sidebar.after_setup.take();
        let after_fork = after.clone();
        if let Some(marker) = &after {
            options = super::setup_wait::gated(options, marker);
        }
        // That the tab is such a chat is known before the chat is. Written before the client runs: it names its
        // record in this file, which must not be emptied after that.
        if over_protocol && let Some(file) = &status {
            let _ = std::fs::write(crate::acp::marker(file), "");
        }
        if structured && let Some(file) = &status {
            let _ = std::fs::write(crate::structured::marker(file), "");
        }
        let key = launch.tab_key();
        let pasted = !structured
            && launch
                .prompt
                .as_ref()
                .is_some_and(|p| !launch.prompt_is_argument(p));
        let beside = self.active_pane();
        self.open_tab(options, beside, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.host = launch.host;
        }
        self.mark_host_panes(cx);
        // What is not on its command line is entered once it takes input.
        if let Some(prompt) = &launch.prompt
            && pasted
        {
            self.paste_after(prompt.clone(), launch.name.clone(), after, window, cx);
        }
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(launch.name);
            tab.status_file = status;
            tab.agent = key;
        }
        if !resumed || over_protocol || structured {
            self.open_as_chat(window, cx);
        }
        if let Some(draft) = self.take_fork_draft() {
            self.draft_of_fork(draft, after_fork, window, cx);
        }
        self.remember();
    }

    /// Say that the workspace the agent starts in is trusted, when its project wants that.
    fn trust_folder(&self, launch: &Launch, directory: Option<&Path>) {
        let directory = launch.directory.as_deref().or(directory);
        let (Some(claude), Some(directory), Some(id)) = (&self.claude_home, directory, launch.id)
        else {
            return;
        };
        if launch.host.is_some() || !self.agents.trust_folders {
            return;
        }
        let repositories = self.sidebar.projects.iter().map(|p| &p.repository);
        let trusted = crate::agent_trust::before_start(
            claude,
            id,
            repositories,
            &launch.environment,
            directory,
        );
        // The agent asks then.
        if let Err(error) = trusted {
            eprintln!("orcxide: folder trust: {error}");
        }
    }

    /// Have the hooks of orcxide run by the Codex that is about to start.
    pub(super) fn trust_hooks(&mut self, launch: &Launch) {
        let Some(places) = &self.hook_places else {
            return;
        };
        let off = !self.agents.status_hooks || self.agents.disabled.iter().any(|id| id == "codex");
        if launch.id != Some("codex") || launch.host.is_some() || off {
            return;
        }
        let home = crate::agent_trust::codex_home(places, &launch.environment);
        // When this fails, the run is given its hooks on the command line.
        self.trust_codex(home);
    }

    /// Give an agent that starts in the home of `bot` what the bot is.
    pub(super) fn told_by_bot(&mut self, launch: &mut Launch, bot: Option<&Bot>, resumed: bool) {
        if launch.key.is_some()
            && let Some(bot) = bot
            && let Some(store) = &self.bots.store
        {
            if let Err(error) = for_bot(launch, store, bot, resumed) {
                self.sidebar.report(bots::said(&error));
            }
            grant_secrets(launch, bot);
        }
    }

    /// What starts `launch`, in its own directory or else in `directory`, and the file it reports in.
    pub(super) fn launch_options(
        &mut self,
        launch: &Launch,
        directory: Option<PathBuf>,
        cx: &App,
    ) -> (SpawnOptions, Option<PathBuf>) {
        let status = self.new_status_file();
        let launch = &self.with_visuals(launch.clone(), cx);
        let mut options = terminal_command(
            launch,
            &self.hook_program,
            status.as_deref(),
            launch.directory.clone().or(directory),
            self.session_roots.as_ref(),
        );
        // The pane reports where its agent does.
        if let Some(file) = &status {
            let file = file.to_string_lossy().into_owned();
            options.environment.push((FILE_VARIABLE.to_owned(), file));
        }
        (options, status)
    }

    /// A file that does not exist yet, for one agent to report in.
    fn new_status_file(&mut self) -> Option<PathBuf> {
        let file = self.status_path()?;
        fs::write(&file, "running").ok()?;
        Some(file)
    }

    /// Where an agent can report, in a directory of the user alone.
    pub(super) fn status_path(&mut self) -> Option<PathBuf> {
        let id = self.next_id();
        let directory = self.status_directory.as_ref()?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .ok()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        Some(directory.join(format!("{}-{}", now.as_nanos(), id)))
    }

    /// Read what the agents say, again and again while the window lives.
    pub(super) fn watch_agents(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for tick in 1_u32.. {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let told = this.update_in(cx, |this, window, cx| {
                    this.read_statuses(window, cx);
                    this.read_children(cx);
                    this.read_lifetimes(cx);
                    for pane in this.shown_chats() {
                        this.with_chat(pane, |this| this.read_chat_workers(cx));
                    }
                    this.read_dashboard(cx);
                    this.open_asked(window, cx);
                    this.answer_cookie_requests(window, cx);
                    this.follow_disk(window, cx);
                    this.save_when_quiet(window, cx);
                    this.keep_for_restart(cx);
                    this.check_file(cx);
                    this.follow_diff_tabs(window, cx);
                    this.follow_notebooks(window, cx);
                    this.send_queued(cx);
                    this.follow_limits(window, cx);
                    this.follow_cache(cx);
                    this.follow_souls(window, cx);
                    this.say_hook_failures(cx);
                    this.follow_home_chats();
                    this.follow_runs(cx);
                    this.follow_results(window, cx);
                    // What the bots are owed is given once, by the main window.
                    if !this.is_secondary() {
                        this.follow_items(window, cx);
                        if tick % REREAD == 1 {
                            this.follow_run_notices(window, cx);
                            this.follow_snoozes(window, cx);
                        }
                        this.follow_groups(window, cx);
                        if tick % TIDY_EVERY_TICKS == 1 {
                            this.follow_tidies(window, cx);
                            this.follow_looks(window, cx);
                        }
                        this.give_unsent(window, cx);
                    }
                    // What was said or made outside of the window, as by an agent, is read in too.
                    if tick.is_multiple_of(REREAD) {
                        this.refresh(window, cx);
                        if matches!(
                            this.side,
                            Some(Side::BotHome | Side::BotChats | Side::BotConnectors)
                        ) {
                            this.read_bot_page(cx);
                        }
                    }
                    // Hosts are asked much less often: each question is a connection.
                    if tick % ASK_HOSTS == 1 && !this.is_secondary() {
                        this.read_hosts(window, cx);
                    }
                    if !this.is_secondary() {
                        this.hook_hosts(cx);
                    }
                    if tick.is_multiple_of(REREAD) && !this.is_secondary() {
                        this.follow_history_sweep(cx);
                        this.check_connections(window, cx);
                    }
                });
                if told.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Keep the chats in step with their panes and with what their agents wrote and ask.
    fn follow_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prune_chats(cx);
        for pane in self.shown_chats() {
            self.with_chat(pane, |this| {
                this.follow_stop(window, cx);
                this.read_question(window, cx);
            });
        }
        self.read_chat(window, cx);
        // The clock of a turn and the countdown of a retry move though nothing was written.
        let counts = self.shown_chats().into_iter();
        if counts
            .filter_map(|pane| self.chat_in(pane))
            .any(Self::works)
        {
            cx.notify();
        }
        self.follow_sign_ins(cx);
        self.follow_suggestions(window, cx);
        self.follow_ci(cx);
        self.mark_new_rows(window, cx);
    }

    /// What follows from turns that began and ended; whether anything new is to be drawn.
    fn turns_moved(
        &mut self,
        began: Vec<(PathBuf, PathBuf)>,
        rested: Vec<PathBuf>,
        ended: Vec<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        // Before the next turn of one of these chats is begun.
        let said = self.end_turns(ended);
        for (path, file) in began {
            self.begin_turn(&path, &file);
            self.name_after_first_request(path, &file, window, cx);
        }
        for home in rested {
            self.note_memory_of(&home);
        }
        said
    }

    pub(super) fn read_statuses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        let mut calls = Vec::new();
        // Where an agent began to work, and where it reports.
        let mut began = Vec::new();
        // Where an agent came to rest.
        let mut rested = Vec::new();
        // The chats whose turn ended, by where they report.
        let mut ended = Vec::new();
        // The panes whose agent began to work, or left that.
        let mut edges = Vec::new();
        let looking = window.is_window_active();
        let present = self.attention.present();
        let active = self.active;
        let quiet_when_focused = self.notifications.suppress_when_focused;
        for (at, workspace) in self.workspaces.iter_mut().enumerate() {
            for (index, tab) in workspace.tabs.iter_mut().enumerate() {
                if let Some((agent, found)) = told_limits(tab) {
                    self.rates.told(&agent, &found, super::rates::now());
                    self.inbox.limits.insert(agent, found);
                }
                let shown = looking && at == active && index == workspace.current;
                // What is on screen is read once the user is there to read it.
                let seen = shown && present;
                changed |= seen_at_last(&mut self.attention.unseen, tab, seen);
                // A terminal that was looked at is the user's: an automation does not close it.
                note_seen(tab.status_file.as_deref().filter(|_| seen));
                let (found, typed, spoke) = speaking(
                    &mut self.panes,
                    tab,
                    seen,
                    &mut edges,
                    &self.agents.custom,
                    cx,
                );
                if self.agents.name_tabs && (tab.agent.is_some() || typed.is_some()) {
                    let file = spoke.as_deref().or(tab.status_file.as_deref());
                    changed |= name_tab(&mut self.inbox.titles, tab, file);
                }
                let resting = !seen && says_done(tab.status_file.as_deref());
                tab.idle_since = resting.then(|| tab.idle_since.unwrap_or_else(Instant::now));
                if found == tab.status {
                    continue;
                }
                // What was brought back is what was cleared; what happens after that is new.
                if tab.status.is_some() || found == Some(Status::Working) {
                    tab.cleared = None;
                }
                tab.status = found;
                // What begins to work was taken up, by whoever. A status that stood from before the restart is
                // read first, and says nothing.
                if found == Some(Status::Working) && tab.status.is_some() {
                    tab.to_resume = false;
                }
                self.sidebar.dismissed.remove(&tab.id);
                if found == Some(Status::Working)
                    && let (Some(path), Some(file)) = (&workspace.path, &spoke)
                {
                    began.push((path.clone(), file.clone()));
                }
                workspace.stirred = Some(super::now());
                changed = true;
                note_rest(
                    found,
                    workspace.path.as_deref(),
                    tab,
                    spoke.as_ref(),
                    &mut rested,
                    &mut ended,
                );
                if let Some(status) = found {
                    let said = spoke.as_deref().and_then(Said::read);
                    // A bot that ends a turn with only the quiet marker has nothing to tell.
                    if quiet_bot(
                        &self.bots.list,
                        workspace.path.as_deref(),
                        status,
                        said.as_ref(),
                    ) {
                        continue;
                    }
                    tab.unread = !seen && !matches!(status, Status::Working | Status::Running);
                    if shown && !seen && tab.unread {
                        self.attention.unseen.insert(tab.id);
                    }
                    // As in Orca, nothing is said of the workspace that is shown in the focused window.
                    if looking && at == active && quiet_when_focused {
                        continue;
                    }
                    let agent = called(tab, typed);
                    let told = spoke.clone().or_else(|| tab.status_file.clone());
                    calls.push((tab.id, agent, workspace.path.clone(), (status, told), said));
                }
            }
        }
        self.count_work(edges, cx);
        changed |= self.turns_moved(began, rested, ended, window, cx);
        self.call_all(looking, present, calls, window, cx);
        self.watch_codex_servers(Instant::now(), cx);
        self.hibernate(window, cx);
        self.follow_chats(window, cx);
        changed |= self.follow_names(cx);
        self.follow_idle(window, cx);
        self.keep_awake();
        self.count_unread(cx);
        changed |= self.follow_bot_rows(cx);
        if changed {
            // What was working is what a restart asks to carry on.
            self.remember();
            self.read_dashboard(cx);
            cx.notify();
        }
        self.note_threads(cx);
    }

    /// Tell the user of what the agents came to: `told` is where each of them reports.
    fn call_all(
        &mut self,
        looking: bool,
        present: bool,
        calls: Vec<Call>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // Before what is new: what was seen or answered since is taken back.
        self.retire_announced(looking && present);
        if !looking && !calls.is_empty() {
            self.mark_tray(cx);
        }
        for (tab, agent, path, (status, told), said) in calls {
            let ending = told.as_deref().and_then(crate::outcome::read);
            let came = (status, ending, said.as_ref());
            self.call_for(tab, &agent, path.as_deref(), came, window, cx);
        }
    }

    /// Whether an agent of a workspace wanted the user, who has not looked since.
    pub(super) fn is_unread(&self, path: &PathBuf) -> bool {
        let marked = self
            .bots
            .list
            .iter()
            .any(|bot| &bot.home == path && self.bots.layout.unread.contains(&bot.folder));
        let mut tabs = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(path))
            .flat_map(|w| &w.tabs);
        marked || tabs.any(|tab| tab.unread)
    }

    /// What the most demanding agent of a workspace is doing.
    pub(super) fn agent_status(&self, path: &PathBuf) -> Option<Status> {
        self.workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(path))
            .flat_map(|w| &w.tabs)
            .filter_map(|tab| tab.status)
            .max()
    }
}
