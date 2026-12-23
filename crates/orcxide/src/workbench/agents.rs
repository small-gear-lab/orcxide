//! Starting an agent in a tab.

use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::{AGENTS, Session, find_command};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use crate::config::AgentsConfig;
use crate::status::{FILE_VARIABLE, Status, claude_settings};

/// An agent as it would be started now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    /// Where to start it, when not in the workspace that is shown.
    directory: Option<PathBuf>,
    /// Of the catalog; absent for a command of the user.
    id: Option<&'static str>,
    pub(super) name: String,
    program: PathBuf,
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
}

/// Runs the agent, says how it ended, and then runs a shell, so that what it left on the screen stays.
const THEN_A_SHELL: &str = r#"shell=$1; hook=$2; shift 2; "$@"; code=$?; "$hook" hook exited $code; echo "[exited with $code]"; exec $shell"#;

impl Workbench {
    pub fn set_agents(&mut self, agents: AgentsConfig) {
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
                name: custom.name.clone(),
                program: find_command(command, &search).unwrap_or_else(|| command.into()),
                arguments: arguments.to_vec(),
                environment: Vec::new(),
            })
        });
        known.chain(custom).collect()
    }

    /// Continue a past conversation, where it was held.
    pub(super) fn resume(
        &mut self,
        session: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut launch) = self
            .launches()
            .into_iter()
            .find(|l| l.id == Some(session.agent))
        else {
            self.sidebar
                .report(format!("{} is not installed", session.agent));
            cx.notify();
            return;
        };
        let resume = if session.agent == "codex" {
            "resume"
        } else {
            "--resume"
        };
        launch
            .arguments
            .extend([resume.to_owned(), session.id.clone()]);
        if let Some(directory) = session.directory.clone().filter(|d| d.is_dir()) {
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
        let mut arguments: Vec<String> = launch
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        if let Some(file) = &status {
            arguments.push(format!("{FILE_VARIABLE}={}", file.display()));
        }
        arguments.extend(["sh", "-c", THEN_A_SHELL, "orcxide"].map(str::to_owned));
        arguments.push(shell);
        arguments.push(self.hook_program.clone());
        arguments.push(launch.program.to_string_lossy().into_owned());
        arguments.extend(launch.arguments);
        // Claude Code takes more settings for one run, so that its own files are not touched.
        if launch.id == Some("claude") {
            arguments.push("--settings".to_owned());
            arguments.push(claude_settings(&self.hook_program));
        }
        let beside = self.active_pane();
        let options = SpawnOptions {
            command: Some(("env".to_owned(), arguments)),
            working_directory: launch.directory.or_else(|| self.workspace().path.clone()),
        };
        self.open_tab(options, beside, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(launch.name);
            tab.status_file = status;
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
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update_in(cx, Self::read_statuses).is_err() {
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
                let found = tab.status_file.as_deref().and_then(Status::read);
                if found == tab.status {
                    continue;
                }
                tab.status = found;
                changed = true;
                let seen = looking && at == active && index == workspace.current;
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
