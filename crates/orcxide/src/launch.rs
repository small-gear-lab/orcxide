//! How an agent of the catalog, or a command of the user, is started: by the window and by the command line.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use orcxide_core::{
    AGENTS, BOUND_PROJECT_VARIABLE, Bot, BotError, Bots, Permissions, Roots,
    SECRET_GRANTS_VARIABLE, add_prompt, bot_first_prompt, bot_instructions, find_command,
    model_arguments, names_a_model,
};
use orcxide_terminal::SpawnOptions;

use crate::config::{Account, AgentsConfig};
use crate::mcp::{self, McpServer};
use crate::opencode;
use crate::saved::OnHost;
use crate::status::{
    AGENT_VARIABLE, FILE_VARIABLE, claude_settings, codex_hook_overrides, codex_notify,
    codex_notify_override, status_line,
};

/// Runs the agent, says how it ended, and then runs a shell, so that what it left on the screen stays.
const THEN_A_SHELL: &str = r#"shell=$1; hook=$2; shift 2; "$@"; code=$?; "$hook" hook exited $code; echo "[exited with $code]"; unset ORCXIDE_AGENT ORCXIDE_HOOKS_GIVEN; exec $shell"#;

/// The variable that names the folder of the bot a chat is of.
pub const BOT_VARIABLE: &str = "ORCXIDE_BOT";

/// An agent as it would be started now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// Where to start it, when not in the workspace that is shown.
    pub directory: Option<PathBuf>,
    /// Of the catalog; absent for a command of the user.
    pub id: Option<&'static str>,
    /// The id, with the account after a `:` when it is not the usual one.
    pub key: Option<String>,
    pub name: String,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
    /// The MCP servers for this agent, of which its workspace decides.
    pub mcp_servers: Vec<McpServer>,
    /// What the agent is asked first.
    pub prompt: Option<String>,
    /// The SSH host it runs on.
    pub host: Option<OnHost>,
}

/// The installed agents and the commands of the user.
pub fn launches_of(agents: &AgentsConfig, search: &OsStr) -> Vec<Launch> {
    let known = AGENTS.iter().filter_map(|agent| {
        let program = agent.installed(search)?;
        let own = agents.settings.get(agent.id);
        let permissions = own
            .and_then(|s| s.permissions)
            .unwrap_or(agents.permissions);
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
            mcp_servers: agents.mcp_servers.clone(),
            prompt: None,
            host: None,
        })
    });
    let custom = agents.custom.iter().filter_map(|custom| {
        let (command, arguments) = custom.command.split_first()?;
        Some(Launch {
            directory: None,
            id: None,
            key: None,
            name: custom.name.clone(),
            program: find_command(command, search).unwrap_or_else(|| command.into()),
            arguments: arguments.to_vec(),
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
        })
    });
    let mut launches: Vec<Launch> = known.collect();
    // Each account is offered after the usual one of its agent.
    for account in agents.accounts.iter().rev() {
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

/// Give a new session of a plain agent the account that is chosen for it. A conversation that goes on stays with the
/// one it was had with.
pub fn select_account(launch: &mut Launch, agents: &AgentsConfig) {
    // The directory of an account is of this computer.
    let plain = launch.id.filter(|id| launch.key.as_deref() == Some(*id));
    let Some(id) = plain.filter(|_| launch.host.is_none()) else {
        return;
    };
    let chosen = agents.selected.get(id).and_then(|name| {
        let accounts = agents.accounts.iter();
        accounts
            .into_iter()
            .find(|a| a.agent == id && &a.name == name)
    });
    let (Some(account), Some(variable)) = (chosen, Account::variable(id)) else {
        return;
    };
    launch.key = Some(format!("{id}:{}", account.name));
    launch.name = format!("{} ({})", launch.name, account.name);
    launch.environment.push((
        variable.to_owned(),
        account.directory.to_string_lossy().into_owned(),
    ));
}

/// Where the sign-ins of the accounts that are added in the window are kept: in the data directory of the user.
pub fn accounts_of_user() -> Option<PathBuf> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("XDG_DATA_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("orcxide/accounts"))
}

/// The folder where the homes of the bots are: in the data directory of the user, apart for each profile.
pub fn bots_of_user() -> Option<Bots> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("XDG_DATA_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".local/share")))
        .map(|data| {
            let bots = Bots::new(data.join("orcxide/bots"));
            match orcxide_core::Places::of_user() {
                Some(places) => bots.with_registry(places.registry),
                None => bots,
            }
        })
}

/// Give a launch in the home of `bot` what the bot is told in every chat, and to a new chat the model of the bot.
pub fn for_bot(launch: &mut Launch, bots: &Bots, bot: &Bot, resumed: bool) -> Result<(), BotError> {
    // Its model is one of its own agent; a side chat with another takes that one's choice.
    let own = launch.key.as_ref() == Some(&bot.settings.agent) || launch.name == bot.settings.agent;
    if !resumed
        && own
        && let (Some(agent), Some(model)) = (launch.id, &bot.settings.model)
        && !names_a_model(agent, &launch.arguments)
    {
        launch.arguments.extend(model_arguments(agent, model));
    }
    if let (Some(id), Some(permissions)) = (launch.id, bot.settings.permissions) {
        allow(launch, id, permissions);
    }
    launch
        .environment
        .push((BOT_VARIABLE.to_owned(), bot.folder.clone()));
    give_skills(launch, bots, bot);
    if let Some(project) = &bot.settings.project {
        give_project(launch, project);
    }
    give_tools(launch, bot);
    let file = bots.write_preamble(bot)?;
    let (arguments, words) = bot_instructions(launch.id, &file);
    launch.arguments.extend(arguments);
    // A conversation that goes on has them already.
    if let Some(words) = words.filter(|_| !resumed) {
        launch.prompt = Some(bot_first_prompt(&words, launch.prompt.as_deref()));
    }
    Ok(())
}

/// The variables of the project the bot is bound to, and the MCP servers the user set for its workspaces.
fn give_project(launch: &mut Launch, project: &Path) {
    let path = project.to_string_lossy().into_owned();
    launch
        .environment
        .push((BOUND_PROJECT_VARIABLE.to_owned(), path));
    for server in &mut launch.mcp_servers {
        if server.is_in(Some(project)) {
            // It works for this project wherever its chat is.
            server.directories.clear();
        }
    }
}

/// Let a chat that the owner starts have the secrets of the bound project that the bot was granted. What runs
/// unattended does not get them.
pub fn grant_secrets(launch: &mut Launch, bot: &Bot) {
    let grants = &bot.settings.secret_grants;
    if bot.settings.project.is_some() && launch.host.is_none() && !grants.is_empty() {
        launch
            .environment
            .push((SECRET_GRANTS_VARIABLE.to_owned(), grants.join(",")));
    }
}

/// Claude Code loads the skills of added folders: that of the linked projects, and the home of a bot whose chats
/// work elsewhere. Other agents are told of them by the preamble.
fn give_skills(launch: &mut Launch, bots: &Bots, bot: &Bot) {
    let linked = bots.sync_skills(bot).unwrap_or_else(|error| {
        eprintln!("orcxide: the skills of {}: {error}", bot.name);
        None
    });
    if launch.id != Some("claude") {
        return;
    }
    let home = bot
        .settings
        .directory
        .is_some()
        .then(|| bot.home.clone())
        .filter(|home| !orcxide_core::own_skills(home).is_empty());
    for folder in linked.into_iter().chain(home) {
        launch
            .arguments
            .push(format!("--add-dir={}", folder.display()));
    }
}

/// The tools of the bot's own, beside those every agent gets. One of the same name takes its place.
fn give_tools(launch: &mut Launch, bot: &Bot) {
    match crate::bot_tools::read(&bot.home) {
        Ok(tools) => {
            launch
                .mcp_servers
                .retain(|server| tools.iter().all(|tool| tool.name != server.name));
            let program = std::env::current_exe().map_or_else(
                |_| "orcxide".to_owned(),
                |program| program.display().to_string(),
            );
            let handed = tools
                .into_iter()
                .map(|tool| crate::bot_tools::handed(&bot.home, tool, &program));
            launch.mcp_servers.extend(handed);
        }
        Err(error) => eprintln!("orcxide: the tools of {}: {error}", bot.name),
    }
}

/// Let the agent of `launch` do what `permissions` says, whatever the settings had let it do.
fn allow(launch: &mut Launch, id: &str, permissions: Permissions) {
    let Some(agent) = AGENTS.iter().find(|agent| agent.id == id) else {
        return;
    };
    let base = agent.launch(Permissions::Manual).0.len();
    for level in [Permissions::Auto, Permissions::Yolo] {
        let (arguments, environment) = agent.launch(level);
        let added = &arguments[base..];
        if !added.is_empty()
            && let Some(at) = launch
                .arguments
                .windows(added.len())
                .position(|w| w == added)
        {
            launch.arguments.drain(at..at + added.len());
        }
        launch.environment.retain(|set| !environment.contains(set));
    }
    let (arguments, environment) = agent.launch(permissions);
    // Before what is appended to the agent's own, as at any start.
    launch
        .arguments
        .splice(0..0, arguments[base..].iter().cloned());
    launch.environment.extend(environment);
}

/// The settings files that Claude Code reads for a run there, the nearest first.
fn claude_settings_files(
    launch: &Launch,
    directory: Option<&Path>,
    roots: Option<&Roots>,
) -> Vec<PathBuf> {
    let project = directory.into_iter().flat_map(|directory| {
        ["settings.local.json", "settings.json"].map(|name| directory.join(".claude").join(name))
    });
    let account = launch
        .environment
        .iter()
        .find(|(name, _)| name == "CLAUDE_CONFIG_DIR")
        .map(|(_, value)| PathBuf::from(value));
    let user = account
        .or_else(|| roots.map(|r| r.claude.clone()))
        .map(|directory| directory.join("settings.json"));
    project.chain(user).collect()
}

/// The terminal to open for `launch`. The hooks of the agent write to `status`.
pub fn terminal_command(
    launch: &Launch,
    program: &str,
    status: Option<&Path>,
    directory: Option<PathBuf>,
    roots: Option<&Roots>,
) -> SpawnOptions {
    // In tests the shell that stays is not the one of whoever runs them.
    let shell = if cfg!(test) {
        "cat".to_owned()
    } else {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned());
        format!("{shell} -l")
    };
    let mut arguments: Vec<String> = launch
        .environment
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    // For an agent that is told to write how far it is: `"$ORCXIDE_CLI" worktree set --comment ...`.
    arguments.push(format!("ORCXIDE_CLI={program}"));
    // What the installed hooks of another agent report from in here is not about this one.
    if let Some(agent) = launch.id {
        arguments.push(format!("{AGENT_VARIABLE}={agent}"));
    }
    // It gets its hooks on the command line.
    if launch.id == Some("claude") {
        arguments.push(format!("{}=1", crate::agent_hooks::GIVEN_VARIABLE));
    }
    if let Some(file) = status {
        arguments.push(format!("{FILE_VARIABLE}={}", file.display()));
    }
    let opencode_2 =
        matches!(launch.id, Some("opencode" | "opencode2")) && opencode::is_2(&launch.program);
    if opencode_2
        && let Some(config) = status.and_then(|status| {
            let theirs = launch
                .environment
                .iter()
                .find(|(name, _)| name == opencode::CONFIG_VARIABLE)
                .map(|(_, value)| value.clone())
                .or_else(|| std::env::var(opencode::CONFIG_VARIABLE).ok());
            opencode::config(status, theirs.as_deref())
        })
    {
        arguments.push(format!("{}={config}", opencode::CONFIG_VARIABLE));
    }
    arguments.extend(["sh", "-c", THEN_A_SHELL, "orcxide"].map(str::to_owned));
    arguments.push(shell);
    arguments.push(program.to_owned());
    arguments.push(launch.program.to_string_lossy().into_owned());
    arguments.extend(launch.arguments.iter().cloned());
    if opencode_2 && !launch.arguments.iter().any(|a| a == "--standalone") {
        arguments.push("--standalone".to_owned());
    }
    if let Some(agent) = launch.id {
        arguments.extend(mcp::arguments(
            agent,
            &launch.mcp_servers,
            directory.as_deref(),
        ));
    }
    arguments.extend(hook_arguments(launch, program, directory.as_deref(), roots));
    // The last, as `--` ends the options.
    if let Some(prompt) = &launch.prompt {
        add_prompt(launch.id, &mut arguments, prompt);
    }
    SpawnOptions {
        environment: Vec::new(),
        command: Some(("env".to_owned(), arguments)),
        working_directory: directory,
    }
}

/// What is added to the arguments so that the agent tells `program` what it does. Nothing of the user is changed.
fn hook_arguments(
    launch: &Launch,
    program: &str,
    directory: Option<&Path>,
    roots: Option<&Roots>,
) -> Vec<String> {
    match launch.id {
        // Codex tells the command it is given that a turn ended, and its hooks the rest.
        Some("codex") => {
            let home = launch
                .environment
                .iter()
                .find(|(name, _)| name == "CODEX_HOME")
                .map(|(_, value)| PathBuf::from(value))
                .or_else(|| roots.map(|r| r.codex.clone()));
            let theirs = home.map_or_default(|home| codex_notify(&home.join("config.toml")));
            let mut arguments = vec!["-c".to_owned(), codex_notify_override(program, &theirs)];
            arguments.extend(codex_hook_overrides(program));
            arguments
        }
        // Claude Code takes more settings for one run, so that its own files are not touched.
        Some("claude") => {
            let line = status_line(&claude_settings_files(launch, directory, roots));
            vec!["--settings".to_owned(), claude_settings(program, line)]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{AGENTS, Permissions};

    #[test]
    fn what_a_bot_may_do_takes_the_place_of_what_the_settings_allow() {
        let claude = AGENTS.iter().find(|a| a.id == "claude").expect("claude");
        let with = |level| {
            let mut arguments = claude.launch(level).0;
            arguments.push("--verbose".to_owned());
            arguments
        };
        let mut launch = super::Launch {
            directory: None,
            id: Some("claude"),
            key: Some("claude".to_owned()),
            name: "Claude".to_owned(),
            program: "claude".into(),
            arguments: with(Permissions::Yolo),
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
        };
        super::allow(&mut launch, "claude", Permissions::Manual);
        assert_eq!(launch.arguments, with(Permissions::Manual));
        super::allow(&mut launch, "claude", Permissions::Yolo);
        assert_eq!(launch.arguments, with(Permissions::Yolo));
    }

    #[test]
    fn a_bound_bot_takes_its_projects_servers_and_only_its_owner_hands_it_secrets() {
        let root = std::env::temp_dir().join(format!("orcxide-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bots = orcxide_core::Bots::new(root.join("bots"));
        let settings = orcxide_core::BotSettings {
            agent: "claude".to_owned(),
            model: None,
            directory: None,
            permissions: None,
            project: Some("/srv/app".into()),
            secret_grants: vec!["A".to_owned(), "B".to_owned()],
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            items_stale: None,
        };
        let bot = bots.create("Scout", settings).expect("made");
        let server = |name: &str, directory: &str| crate::mcp::McpServer {
            name: name.to_owned(),
            command: Some("serve".to_owned()),
            args: Vec::new(),
            url: None,
            env_vars: Vec::new(),
            agents: Vec::new(),
            directories: vec![directory.into()],
        };
        let mut launch = super::Launch {
            directory: None,
            id: Some("claude"),
            key: Some("claude".to_owned()),
            name: "Claude".to_owned(),
            program: "claude".into(),
            arguments: Vec::new(),
            environment: Vec::new(),
            mcp_servers: vec![server("app", "/srv/app"), server("other", "/srv/other")],
            prompt: None,
            host: None,
        };
        super::for_bot(&mut launch, &bots, &bot, false).expect("told");
        let value = |launch: &super::Launch, name: &str| {
            let found = launch.environment.iter().find(|(n, _)| n == name);
            found.map(|(_, value)| value.clone())
        };
        let bound = value(&launch, orcxide_core::BOUND_PROJECT_VARIABLE);
        assert_eq!(bound.as_deref(), Some("/srv/app"));
        assert!(launch.mcp_servers[0].is_in(Some(&bot.home)));
        assert!(!launch.mcp_servers[1].is_in(Some(&bot.home)));
        // Secrets are not part of being the bot: what runs unattended goes without them.
        assert_eq!(value(&launch, orcxide_core::SECRET_GRANTS_VARIABLE), None);
        super::grant_secrets(&mut launch, &bot);
        let grants = value(&launch, orcxide_core::SECRET_GRANTS_VARIABLE);
        assert_eq!(grants.as_deref(), Some("A,B"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
