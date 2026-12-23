//! Starting an agent in a tab.

use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::{AGENTS, Roots, claude_limits, find_command};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use crate::config::{Account, AgentsConfig};
use crate::saved::Asleep;
use crate::status::{
    FILE_VARIABLE, Status, claude_settings, codex_notify, codex_notify_override, limits_file,
    session_file, status_line,
};

/// An agent as it would be started now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    /// Where to start it, when not in the workspace that is shown.
    directory: Option<PathBuf>,
    /// Of the catalog; absent for a command of the user.
    id: Option<&'static str>,
    /// The id, with the account after a `:` when it is not the usual one.
    key: Option<String>,
    pub(super) name: String,
    program: PathBuf,
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
}

/// Every this many seconds the repositories are read again.
const REREAD: u32 = 5;

/// Runs the agent, says how it ended, and then runs a shell, so that what it left on the screen stays.
const THEN_A_SHELL: &str = r#"shell=$1; hook=$2; shift 2; "$@"; code=$?; "$hook" hook exited $code; echo "[exited with $code]"; exec $shell"#;

impl Workbench {
    pub fn set_agents(&mut self, agents: AgentsConfig) {
        self.hibernate_after = (agents.hibernate_after_minutes > 0)
            .then(|| Duration::from_secs(u64::from(agents.hibernate_after_minutes) * 60));
        self.agents = agents;
    }

    /// The installed agents and the commands of the user.
    pub(super) fn launches(&self) -> Vec<Launch> {
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default();
        let known = AGENTS.iter().filter_map(|agent| {
            let program = agent.installed(&search)?;
            let own = self.agents.settings.get(agent.id);
            let permissions = own
                .and_then(|s| s.permissions)
                .unwrap_or(self.agents.permissions);
            let (mut arguments, mut environment) = agent.launch(permissions);
            if let Some(own) = own {
                arguments.extend(own.args.iter().cloned());
                environment.extend(own.env.iter().map(|(n, v)| (n.clone(), v.clone())));
            }
            Some(Launch {
                directory: None,
                id: Some(agent.id),
                key: Some(agent.id.to_owned()),
                name: agent.name.to_owned(),
                program,
                arguments,
                environment,
            })
        });
        let custom = self.agents.custom.iter().filter_map(|custom| {
            let (command, arguments) = custom.command.split_first()?;
            Some(Launch {
                directory: None,
                id: None,
                key: None,
                name: custom.name.clone(),
                program: find_command(command, &search).unwrap_or_else(|| command.into()),
                arguments: arguments.to_vec(),
                environment: Vec::new(),
            })
        });
        let mut launches: Vec<Launch> = known.collect();
        // Each account is offered after the usual one of its agent.
        for account in self.agents.accounts.iter().rev() {
            let Some(at) = launches
                .iter()
                .position(|l| l.key.as_deref() == Some(account.agent.as_str()))
            else {
                continue;
            };
            let Some(variable) = Account::variable(&account.agent) else {
                continue;
            };
            let mut launch = launches[at].clone();
            launch.key = Some(format!("{}:{}", account.agent, account.name));
            launch.name = format!("{} ({})", launch.name, account.name);
            launch.environment.push((
                variable.to_owned(),
                account.directory.to_string_lossy().into_owned(),
            ));
            launches.insert(at + 1, launch);
        }
        launches.into_iter().chain(custom).collect()
    }

    /// Updating the installed agents and installing the others, as offered after the agents.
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
            environment: Vec::new(),
        };
        let updates = AGENTS.iter().filter_map(|agent| {
            let program = agent.installed(&search)?;
            let arguments = agent.update_arguments()?.iter().map(ToString::to_string);
            Some(chore(
                format!("Update {}", agent.name),
                program,
                arguments.collect(),
            ))
        });
        let installs = AGENTS.iter().filter_map(|agent| {
            if agent.installed(&search).is_some() {
                return None;
            }
            let command = agent.install_command()?;
            Some(chore(
                // The whole line is shown: choosing it runs it.
                format!("Install {}: {command}", agent.name),
                "sh".into(),
                vec!["-c".to_owned(), command.to_owned()],
            ))
        });
        updates.chain(installs).collect()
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
        let Some(mut launch) = self
            .launches()
            .into_iter()
            .find(|l| l.key.as_deref() == Some(agent))
        else {
            self.sidebar.report(format!("{agent} is not installed"));
            cx.notify();
            return false;
        };
        let resume = if agent.split(':').next() == Some("codex") {
            "resume"
        } else {
            "--resume"
        };
        launch
            .arguments
            .extend([resume.to_owned(), session.to_owned()]);
        if let Some(directory) = directory.filter(|d| d.is_dir()) {
            // In the workspace that holds that directory, when one is listed.
            let holder = self
                .sidebar
                .worktree_paths()
                .into_iter()
                .filter(|path| directory.starts_with(path))
                .max_by_key(|path| path.as_os_str().len());
            if let Some(path) = holder {
                self.show_workspace(Some(path), window, cx);
            }
            launch.directory = Some(directory);
        }
        self.start_agent(launch, window, cx);
        true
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

    /// Stop the agents that are done and were left alone long enough, and keep what continues them.
    fn hibernate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(after) = self.hibernate_after else {
            return;
        };
        let mut stopped = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let visible = at == self.active && index == workspace.current;
                let idle = tab.idle_since.is_some_and(|since| since.elapsed() >= after);
                // Only a tab that is the agent and nothing else.
                if visible || !idle || tab.layout.panes().len() != 1 {
                    continue;
                }
                let (Some(agent), Some(file)) = (&tab.agent, &tab.status_file) else {
                    continue;
                };
                // Codex says nothing when it starts again, so its `done` cannot be relied on.
                if agent.split(':').next() == Some("codex") {
                    continue;
                }
                let Ok(session) = fs::read_to_string(session_file(file)) else {
                    continue;
                };
                let asleep = Asleep {
                    name: tab.name.clone().unwrap_or_else(|| agent.clone()),
                    agent: agent.clone(),
                    session,
                    directory: self
                        .panes
                        .get(&tab.active)
                        .and_then(|pane| pane.view.read(cx).working_directory()),
                };
                stopped.push((at, tab.active, asleep));
            }
        }
        for (at, pane, asleep) in stopped {
            self.workspaces[at].asleep.push(asleep);
            self.close_pane(pane, window, cx);
        }
    }

    /// Where sessions are read: the usual places, and the directory of each account.
    pub(super) fn session_places(&self) -> Vec<(Option<String>, Roots)> {
        let usual = self.session_roots.clone().map(|roots| (None, roots));
        let accounts = self.agents.accounts.iter().map(|account| {
            // Only the directory of its agent is looked in; the other one is a path without sessions.
            let none = account.directory.join("none");
            let roots = if account.agent == "codex" {
                Roots {
                    claude: none,
                    codex: account.directory.clone(),
                }
            } else {
                Roots {
                    claude: account.directory.clone(),
                    codex: none,
                }
            };
            (Some(account.name.clone()), roots)
        });
        usual.into_iter().chain(accounts).collect()
    }

    /// The settings files that Claude Code reads for a run there, the nearest first.
    fn claude_settings_files(&self, launch: &Launch, directory: Option<&Path>) -> Vec<PathBuf> {
        let project = directory.into_iter().flat_map(|directory| {
            ["settings.local.json", "settings.json"]
                .map(|name| directory.join(".claude").join(name))
        });
        let account = launch
            .environment
            .iter()
            .find(|(name, _)| name == "CLAUDE_CONFIG_DIR")
            .map(|(_, value)| PathBuf::from(value));
        let user = account
            .or_else(|| self.session_roots.as_ref().map(|r| r.claude.clone()))
            .map(|directory| directory.join("settings.json"));
        project.chain(user).collect()
    }

    pub(super) fn start_agent(
        &mut self,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // In tests the shell that stays is not the one of whoever runs them.
        let shell = if cfg!(test) {
            "cat".to_owned()
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned());
            format!("{shell} -l")
        };
        let status = self.new_status_file();
        let directory = launch
            .directory
            .clone()
            .or_else(|| self.workspace().path.clone());
        let mut arguments: Vec<String> = launch
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        // For an agent that is told to write how far it is: `"$ORCXIDE_CLI" worktree set --comment ...`.
        arguments.push(format!("ORCXIDE_CLI={}", self.hook_program));
        if let Some(file) = &status {
            arguments.push(format!("{FILE_VARIABLE}={}", file.display()));
        }
        arguments.extend(["sh", "-c", THEN_A_SHELL, "orcxide"].map(str::to_owned));
        arguments.push(shell);
        arguments.push(self.hook_program.clone());
        arguments.push(launch.program.to_string_lossy().into_owned());
        arguments.extend(launch.arguments.iter().cloned());
        // Codex says only that a turn ended, to the command it is given.
        if launch.id == Some("codex") {
            let home = launch
                .environment
                .iter()
                .find(|(name, _)| name == "CODEX_HOME")
                .map(|(_, value)| PathBuf::from(value))
                .or_else(|| self.session_roots.as_ref().map(|r| r.codex.clone()));
            let theirs = home.map_or_default(|home| codex_notify(&home.join("config.toml")));
            arguments.push("-c".to_owned());
            arguments.push(codex_notify_override(&self.hook_program, &theirs));
        }
        // Claude Code takes more settings for one run, so that its own files are not touched.
        if launch.id == Some("claude") {
            arguments.push("--settings".to_owned());
            let line = status_line(&self.claude_settings_files(&launch, directory.as_deref()));
            arguments.push(claude_settings(&self.hook_program, line));
        }
        let beside = self.active_pane();
        let options = SpawnOptions {
            command: Some(("env".to_owned(), arguments)),
            working_directory: directory,
        };
        self.open_tab(options, beside, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(launch.name);
            tab.status_file = status;
            tab.agent = launch.key;
        }
        self.remember();
    }

    /// A file that does not exist yet, for one agent to report in.
    fn new_status_file(&mut self) -> Option<PathBuf> {
        let id = self.next_id();
        let directory = self.status_directory.as_ref()?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .ok()?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let file = directory.join(format!("{}-{}", now.as_nanos(), id));
        fs::write(&file, "running").ok()?;
        Some(file)
    }

    /// Read what the agents say, again and again while the window lives.
    pub(super) fn watch_agents(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for tick in 1_u32.. {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let told = this.update_in(cx, |this, window, cx| {
                    this.read_statuses(window, cx);
                    // What was said or made outside of the window, as by an agent, is read in too.
                    if tick.is_multiple_of(REREAD) {
                        this.refresh(window, cx);
                    }
                });
                if told.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn read_statuses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        let mut calls = Vec::new();
        let looking = window.is_window_active();
        let active = self.active;
        for (at, workspace) in self.workspaces.iter_mut().enumerate() {
            for (index, tab) in workspace.tabs.iter_mut().enumerate() {
                if let (Some(agent), Some(file)) = (&tab.agent, &tab.status_file)
                    && let Ok(told) = fs::read_to_string(limits_file(file))
                {
                    let found = claude_limits(&told);
                    if !found.is_empty() {
                        self.limits.insert(agent.clone(), found);
                    }
                }
                let mut found = tab.status_file.as_deref().and_then(Status::read);
                // Codex does not say when it starts again: what was seen done is only running, so that the next
                // end of a turn is news.
                let codex = tab.agent.as_deref().and_then(|a| a.split(':').next()) == Some("codex");
                if codex
                    && looking
                    && at == active
                    && index == workspace.current
                    && found == Some(Status::Done)
                    && let Some(file) = &tab.status_file
                    && fs::read_to_string(file).is_ok_and(|t| t.trim() == "done")
                    && fs::write(file, "running").is_ok()
                {
                    found = Some(Status::Running);
                }
                let seen = looking && at == active && index == workspace.current;
                let resting = tab
                    .status_file
                    .as_deref()
                    .is_some_and(|f| fs::read_to_string(f).is_ok_and(|t| t.trim() == "done"));
                if seen || !resting {
                    tab.idle_since = None;
                } else if tab.idle_since.is_none() {
                    tab.idle_since = Some(Instant::now());
                }
                if found == tab.status {
                    continue;
                }
                tab.status = found;
                changed = true;
                if let Some(status) = found
                    && !seen
                {
                    tab.unread = status != Status::Working && status != Status::Running;
                    let agent = tab.name.clone().unwrap_or_else(|| "An agent".to_owned());
                    calls.push((agent, workspace.path.clone(), status));
                }
            }
        }
        for (agent, path, status) in calls {
            self.call_for(&agent, path.as_deref(), status);
        }
        self.hibernate(window, cx);
        self.read_chat(window, cx);
        self.keep_awake();
        if changed {
            cx.notify();
        }
    }

    /// Whether an agent of a workspace wanted the user, who has not looked since.
    pub(super) fn is_unread(&self, path: &PathBuf) -> bool {
        self.workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(path))
            .flat_map(|w| &w.tabs)
            .any(|tab| tab.unread)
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
