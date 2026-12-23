//! Starting an agent in a tab.

use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::{AGENTS, find_command};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use crate::config::AgentsConfig;

/// An agent as it would be started now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Launch {
    pub(super) name: String,
    program: PathBuf,
    arguments: Vec<String>,
    environment: Vec<(String, String)>,
}

/// Runs the agent, and then a shell, so that what it left on the screen stays.
const THEN_A_SHELL: &str = r#"shell=$1; login=-l; [ "$shell" = cat ] && login=; shift; "$@"; echo "[exited with $?]"; exec "$shell" $login"#;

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
                name: agent.name.to_owned(),
                program,
                arguments,
                environment,
            })
        });
        let custom = self.agents.custom.iter().filter_map(|custom| {
            let (command, arguments) = custom.command.split_first()?;
            Some(Launch {
                name: custom.name.clone(),
                program: find_command(command, &search).unwrap_or_else(|| command.into()),
                arguments: arguments.to_vec(),
                environment: Vec::new(),
            })
        });
        known.chain(custom).collect()
    }

    pub(super) fn start_agent(
        &mut self,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned());
        let mut arguments: Vec<String> = launch
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        arguments.extend(["sh", "-c", THEN_A_SHELL, "orcxide"].map(str::to_owned));
        // In tests the shell that stays is not the one of whoever runs them.
        arguments.push(if cfg!(test) { "cat".to_owned() } else { shell });
        arguments.push(launch.program.to_string_lossy().into_owned());
        arguments.extend(launch.arguments);
        let beside = self.active_pane();
        let options = SpawnOptions {
            command: Some(("env".to_owned(), arguments)),
            working_directory: self.workspace().path.clone(),
        };
        self.open_tab(options, beside, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(launch.name);
        }
        self.remember();
    }
}
