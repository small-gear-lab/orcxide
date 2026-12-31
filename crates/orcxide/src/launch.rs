//! How an agent of the catalog, or a command of the user, is started: by the window and by the command line.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use orcxide_core::{
    AGENTS, Agent, BOUND_PROJECT_VARIABLE, Bot, BotError, Bots, Permissions, Roots,
    SECRET_GRANTS_VARIABLE, add_prompt, bot_first_prompt, bot_instructions, effort_arguments,
    efforts, find_command, model_arguments, names_a_model, names_an_effort, prompt_is_argument,
};
use orcxide_terminal::SpawnOptions;

use crate::account_kinds;
use crate::bot_tool_agents;
use crate::codex_server::{ISOLATE_SCRIPT, ISOLATE_VARIABLE};
use crate::config::{Account, AgentsConfig};
use crate::custom_agents::{self, CustomLaunch, PromptDelivery, StatusPreset};
use crate::mcp::{self, McpServer};
use crate::opencode;
use crate::saved::OnHost;
use crate::status::{
    AGENT_VARIABLE, FILE_VARIABLE, claude_settings, codex_hook_overrides, codex_notify,
    codex_notify_override, status_line,
};

/// Runs the agent, says how it ended, and then runs a shell, so that what it left on the screen stays.
/// Codex looks for a variable of kitty before it shows pictures, which, as in Orca, only it is given.
const THEN_A_SHELL: &str = r#"shell=$1; hook=$2; shift 2
kitty=; if [ "$ORCXIDE_AGENT" = codex ] && [ "$ORCXIDE_IMAGE_PROTOCOL" = kitty ] && [ -z "${KITTY_WINDOW_ID+x}" ]; then kitty=1; export KITTY_WINDOW_ID=0; fi
"$@"; code=$?; [ -z "$kitty" ] || unset KITTY_WINDOW_ID; "$hook" hook exited $code; echo "[exited with $code]"; unset ORCXIDE_AGENT ORCXIDE_HOOKS_GIVEN; exec $shell"#;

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
    /// How many of the first arguments are part of the command, before which nothing is put.
    pub head: usize,
    pub environment: Vec<(String, String)>,
    /// The MCP servers for this agent, of which its workspace decides.
    pub mcp_servers: Vec<McpServer>,
    /// What the agent is asked first.
    pub prompt: Option<String>,
    /// The SSH host it runs on.
    pub host: Option<OnHost>,
    /// Set for an agent of the user.
    pub custom: Option<CustomLaunch>,
}

impl Launch {
    /// Whether `prompt` goes on its command line; otherwise it is pasted once the agent takes input.
    pub fn prompt_is_argument(&self, prompt: &str) -> bool {
        self.custom.as_ref().map_or_else(
            || prompt_is_argument(self.id, prompt),
            |custom| custom.prompt != PromptDelivery::Paste,
        )
    }

    /// Put `prompt` after the `arguments`, when it goes there.
    fn add_prompt(&self, arguments: &mut Vec<String>, prompt: &str) {
        match self.custom.as_ref().map(|c| (c.prompt, &c.flag)) {
            None => add_prompt(self.id, arguments, prompt),
            Some((PromptDelivery::Paste, _)) => {}
            Some((PromptDelivery::Argument, _)) => arguments.push(prompt.to_owned()),
            Some((PromptDelivery::Flag, flag)) => {
                arguments.extend([flag.clone(), prompt.to_owned()]);
            }
        }
    }

    /// The name under which its tab keeps it: the key of the catalog, or the id of one of the user.
    pub fn tab_key(&self) -> Option<String> {
        let custom = || self.custom.as_ref().map(|c| c.id.to_owned());
        self.key.clone().or_else(custom)
    }
}

/// The program and first words that start `agent`: those of the command the user gave in its place, when that
/// can be run, and else the installed one.
pub fn command_of(
    agent: &Agent,
    own: Option<&str>,
    search: &OsStr,
) -> Option<(PathBuf, Vec<String>)> {
    let Some(line) = own.filter(|line| !line.trim().is_empty()) else {
        return Some((agent.installed(search)?, Vec::new()));
    };
    let mut words = crate::bot_tools::words(line)?.into_iter();
    let command = words.next()?;
    let program = if command.contains('/') {
        Some(PathBuf::from(&command)).filter(|program| program.is_file())
    } else {
        find_command(&command, search)
    };
    Some((program?, words.collect()))
}

/// What the settings start `agent` with. Nothing is added where the words of the user, those of the command or its
/// arguments, already say it.
pub fn permissions_of(agents: &AgentsConfig, agent: &Agent, command: &[String]) -> Permissions {
    let own = agents.settings.get(agent.id);
    let said = agent.permission_is_set_by(command)
        || own.is_some_and(|own| agent.permission_is_set_by(&own.args));
    if said {
        return Permissions::Own;
    }
    own.and_then(|own| own.permissions)
        .unwrap_or(agents.permissions)
}

/// The installed agents and the commands of the user.
pub fn launches_of(agents: &AgentsConfig, search: &OsStr) -> Vec<Launch> {
    let enabled = AGENTS.iter().filter(|agent| agents.enabled(agent.id));
    let known = enabled.filter_map(|agent| {
        let own = agents.settings.get(agent.id);
        let (program, mut head) =
            command_of(agent, own.and_then(|s| s.command.as_deref()), search)?;
        let permissions = permissions_of(agents, agent, &head);
        let (added, mut environment) = agent.launch(permissions);
        let words = head.len() + agent.launch(Permissions::Own).0.len();
        let mut arguments = std::mem::take(&mut head);
        arguments.extend(added);
        if let Some(own) = own {
            arguments.extend(own.args.iter().cloned());
            environment.extend(own.env.iter().map(|(n, v)| (n.clone(), v.clone())));
        }
        if agent.id == "codex" && agents.codex_own_server {
            environment.push((ISOLATE_VARIABLE.to_owned(), "1".to_owned()));
        }
        Some(Launch {
            directory: None,
            id: Some(agent.id),
            key: Some(agent.id.to_owned()),
            name: agent.name.to_owned(),
            program,
            arguments,
            head: words,
            environment,
            mcp_servers: own_servers(agents),
            prompt: None,
            host: None,
            custom: None,
        })
    });
    let custom = agents.custom.iter().filter_map(|custom| {
        let program = custom_agents::installed(custom, search)?;
        let environment = custom.env.iter();
        let flag = custom.prompt_flag.as_deref().map(str::trim);
        Some(Launch {
            directory: None,
            id: None,
            key: None,
            name: custom.name.clone(),
            program,
            arguments: custom.command.get(1..).unwrap_or_default().to_vec(),
            head: 0,
            environment: environment
                .map(|(n, v)| (n.clone(), custom_agents::from_home(v)))
                .collect(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: Some(CustomLaunch {
                id: custom_agents::intern(&custom.id, &custom.name),
                prompt: custom.prompt,
                flag: flag.filter(|f| !f.is_empty()).unwrap_or("-p").to_owned(),
                // Turned off with the hooks of all agents.
                status: match custom.status {
                    StatusPreset::ClaudeHooks | StatusPreset::PiExtension
                        if !agents.status_hooks =>
                    {
                        StatusPreset::None
                    }
                    status => status,
                },
            }),
        })
    });
    let mut launches: Vec<Launch> = known.collect();
    // Each account is offered after the usual one of its agent.
    for account in agents.accounts.iter().rev() {
        let of = |key: &Option<String>| {
            let key = key.as_deref();
            key.is_some_and(|key| account_kinds::of_agent(key) == account.agent)
        };
        for at in (0..launches.len()).rev() {
            if of(&launches[at].key) {
                let mut launch = launches[at].clone();
                give_account(&mut launch, account);
                launches.insert(at + 1, launch);
            }
        }
    }
    launches
        .into_iter()
        .chain(custom)
        .chain(protocol_launches(agents, search))
        .collect()
}

/// The agents of the user that speak the Agent Client Protocol and are installed, as their own commands: what
/// makes a chat of one is [`crate::acp::into_chat`].
fn protocol_launches<'a>(
    agents: &'a AgentsConfig,
    search: &'a OsStr,
) -> impl Iterator<Item = Launch> + 'a {
    agents.acp.iter().filter_map(|own| {
        let program = custom_agents::program_of(own.command.first()?, search)?;
        let id = custom_agents::intern(&own.id, &own.name);
        let words = own.command.get(1..).unwrap_or_default();
        let environment = own.env.iter();
        agents.enabled(id).then(|| Launch {
            directory: None,
            id: Some(id),
            key: Some(id.to_owned()),
            name: own.name.clone(),
            program,
            arguments: words.iter().map(|w| custom_agents::from_home(w)).collect(),
            head: 0,
            environment: environment
                .map(|(n, v)| (n.clone(), custom_agents::from_home(v)))
                .collect(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        })
    })
}

/// Give a new session what the settings start one with: the account that is chosen for its agent, and the model
/// and effort of the agent, unless its arguments name their own.
pub fn for_new_session(launch: &mut Launch, agents: &AgentsConfig) {
    select_account(launch, agents);
    let Some(id) = launch.id else {
        return;
    };
    let Some(own) = agents.settings.get(id) else {
        return;
    };
    // An effort is chosen for a model; with another one it may not be offered.
    let Some(model) = own.model.as_deref().filter(|m| !m.is_empty()) else {
        return;
    };
    // After a `--` there are words for the agent, not options.
    let end = launch.arguments.iter().position(|a| a == "--");
    let at = end.unwrap_or(launch.arguments.len());
    if names_a_model(id, &launch.arguments[..at]) {
        return;
    }
    let mut chosen = model_arguments(id, model).to_vec();
    if let Some(effort) = own.effort.as_deref()
        && efforts(id, model).contains(&effort)
        && !names_an_effort(id, &launch.arguments[..at])
    {
        chosen.extend(effort_arguments(id, effort));
    }
    launch.arguments.splice(at..at, chosen);
}

/// Give a new session of a plain agent the account that is chosen for it. A conversation that goes on stays with the
/// one it was had with.
fn select_account(launch: &mut Launch, agents: &AgentsConfig) {
    // The directory of an account is of this computer.
    let plain = launch.id.filter(|id| launch.key.as_deref() == Some(*id));
    let Some(id) = plain.filter(|_| launch.host.is_none()) else {
        return;
    };
    let of = account_kinds::of_agent(id);
    let chosen = agents.selected.get(of).and_then(|name| {
        let mut accounts = agents.accounts.iter();
        accounts.find(|a| a.agent == of && &a.name == name)
    });
    if let Some(account) = chosen {
        give_account(launch, account);
    }
}

/// Have `launch`, of the usual sign-in, use that of `account`.
fn give_account(launch: &mut Launch, account: &Account) {
    let Some(id) = launch.key.take() else {
        return;
    };
    launch.key = Some(format!("{id}:{}", account.name));
    launch.name = format!("{} ({})", launch.name, account.name);
    let was = |name: &str| std::env::var(name).ok();
    let set = account_kinds::launch_environment(&account.agent, &account.directory, was);
    launch.environment.extend(set);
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
            let work = crate::config::Config::load().map(|c| c.bots.work_choices());
            let bots =
                Bots::new(data.join("orcxide/bots")).with_work_choices(work.unwrap_or_default());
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
    if !resumed
        && own
        && let (Some(agent), Some(effort)) = (launch.id, &bot.settings.effort)
        && efforts(agent, bot.settings.model.as_deref().unwrap_or_default())
            .contains(&effort.as_str())
        && !names_an_effort(agent, &launch.arguments)
    {
        launch.arguments.extend(effort_arguments(agent, effort));
    }
    if let (Some(id), Some(permissions)) = (launch.id, bot.settings.permissions) {
        allow(launch, id, permissions);
    }
    launch
        .environment
        .push((BOT_VARIABLE.to_owned(), bot.folder.clone()));
    let work = bot.settings.work.over(bots.work_choices());
    launch.environment.push((
        crate::bot_hook::WORK_VARIABLE.to_owned(),
        crate::bot_hook::work_words(work),
    ));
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

/// The MCP servers of the settings as an agent is handed them: one with a saved value or a sign-in is started
/// through orcxide.
fn own_servers(agents: &AgentsConfig) -> Vec<McpServer> {
    let own = agents.mcp_servers.iter().filter(|s| s.plugin.is_none());
    let own: Vec<McpServer> = own.cloned().collect();
    let Some(home) = &agents.mcp_home else {
        return own;
    };
    let program = this_program();
    // Read again: a plugin can have been turned on or off since the settings were read.
    let added = agents
        .plugin_servers
        .then(|| crate::mcp_plugins::sync(home, &own))
        .transpose()
        .unwrap_or_else(|error| {
            eprintln!("orcxide: the MCP servers of plugins: {error}");
            None
        });
    let kept_in = crate::mcp_plugins::home(home);
    own.into_iter()
        .map(|server| crate::bot_tools::handed(home, server, &program))
        .chain(
            added
                .into_iter()
                .flatten()
                .map(|server| crate::bot_tools::handed(&kept_in, server, &program)),
        )
        .collect()
}

fn this_program() -> String {
    std::env::current_exe().map_or_else(
        |_| "orcxide".to_owned(),
        |program| program.display().to_string(),
    )
}

/// The variables of the project the bot is bound to, and the MCP servers the user set for its workspaces.
fn give_project(launch: &mut Launch, project: &Path) {
    let path = project.to_string_lossy().into_owned();
    launch
        .environment
        .push((BOUND_PROJECT_VARIABLE.to_owned(), path));
    for server in &mut launch.mcp_servers {
        // It works for this project wherever its chat is, and one that the project does not get stays away.
        let has = server.is_in(Some(project));
        server.directories.clear();
        server.except_directories.clear();
        server.only_directories = !has;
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
            let program = this_program();
            let handed = tools.into_iter().map(|tool| McpServer {
                agents: crate::bot_tool_agents::AGENTS.map(str::to_owned).to_vec(),
                ..crate::bot_tools::handed(&bot.home, tool, &program)
            });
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
    let base = agent.launch(Permissions::Own).0.len();
    for level in Permissions::ALL {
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
    let at = launch.head.min(launch.arguments.len());
    launch
        .arguments
        .splice(at..at, arguments[base..].iter().cloned());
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
    arguments.extend(preset_environment(launch, program, status));
    let opencode_2 =
        matches!(launch.id, Some("opencode" | "opencode2")) && opencode::is_2(&launch.program);
    if let Some(config) = opencode_configuration(launch, status, directory.as_deref(), opencode_2) {
        arguments.push(format!("{}={config}", opencode::CONFIG_VARIABLE));
    }
    // Pi is handed an extension that reads the servers of the run from a variable.
    let pi = status
        .filter(|_| launch.id == Some("pi"))
        .and_then(|status| bot_tool_agents::pi(chosen(launch, "pi", directory.as_deref()), status));
    if let Some((_, servers)) = &pi {
        arguments.push(format!("{}={servers}", bot_tool_agents::PI_VARIABLE));
    }
    arguments.extend(["sh", "-c", THEN_A_SHELL, "orcxide"].map(str::to_owned));
    arguments.push(shell);
    arguments.push(program.to_owned());
    let isolated = launch
        .environment
        .iter()
        .any(|(name, value)| name == ISOLATE_VARIABLE && value == "1");
    // The app server of a structured chat is its own, and shares no other.
    if isolated && !crate::structured::is_chat(launch) {
        arguments.extend(["sh", "-c", ISOLATE_SCRIPT, "sh"].map(str::to_owned));
    }
    arguments.push(launch.program.to_string_lossy().into_owned());
    let structured = crate::structured::is_chat(launch);
    let mut own = launch.arguments.clone();
    // The client of a structured chat says the first message itself.
    if let Some(prompt) = launch.prompt.as_ref().filter(|_| structured) {
        crate::structured::add_prompt(&mut own, prompt);
    }
    arguments.append(&mut own);
    // A chat over a protocol runs the agent itself, so that nothing of its own interface is added.
    let over_acp = crate::acp::is_chat(launch);
    let chat = structured || over_acp;
    if opencode_2 && !chat && !launch.arguments.iter().any(|a| a == "--standalone") {
        arguments.push("--standalone".to_owned());
    }
    // A structured chat runs the agent itself, which takes its servers as in a terminal.
    if let Some(agent) = launch.id.filter(|_| !over_acp) {
        let words = mcp::arguments(agent, &launch.mcp_servers, directory.as_deref());
        // An agent stops at a flag it does not know, so an older one is started without the servers.
        if !words.is_empty()
            && bot_tool_agents::flag(agent)
                .is_none_or(|flag| bot_tool_agents::takes_flag(&launch.program, flag))
        {
            arguments.extend(words);
        }
    }
    if let Some((extension, _)) = pi {
        arguments.push("--extension".to_owned());
        arguments.push(extension.display().to_string());
    }
    if !chat {
        arguments.extend(hook_arguments(launch, program, directory.as_deref(), roots));
    }
    // The last, as `--` ends the options.
    if let Some(prompt) = launch.prompt.as_ref().filter(|_| !structured) {
        launch.add_prompt(&mut arguments, prompt);
    }
    let root = rustix::process::geteuid().is_root();
    let sandbox = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let (command, arguments) = without_root_bypass(launch, arguments, root, sandbox);
    SpawnOptions {
        environment: Vec::new(),
        command: Some((command, arguments)),
        working_directory: directory,
    }
}

/// The variable of Claude Code that names folders of plugins to load.
const PLUGIN_DIRS: &str = "CLAUDE_CODE_PLUGIN_DIRS";

/// What has an agent of the user say what it does, as its preset says.
fn preset_environment(launch: &Launch, program: &str, status: Option<&Path>) -> Vec<String> {
    let preset = launch.custom.as_ref().map(|c| c.status);
    match (preset, status.and_then(Path::parent)) {
        (Some(StatusPreset::ClaudeHooks), Some(directory)) => {
            let plugin = match claude_plugin(directory, program) {
                Ok(plugin) => plugin.display().to_string(),
                Err(error) => {
                    eprintln!("orcxide: the hooks of {}: {error}", launch.name);
                    return Vec::new();
                }
            };
            let theirs = launch
                .environment
                .iter()
                .find(|(name, _)| name == PLUGIN_DIRS)
                .map(|(_, value)| value.clone())
                .or_else(|| std::env::var(PLUGIN_DIRS).ok())
                .filter(|dirs| !dirs.is_empty());
            let dirs = theirs.map_or_else(|| plugin.clone(), |dirs| format!("{dirs}:{plugin}"));
            vec![
                format!("{PLUGIN_DIRS}={dirs}"),
                // The hooks of its settings would say the same again.
                format!("{}=1", crate::agent_hooks::GIVEN_VARIABLE),
                format!("{AGENT_VARIABLE}=claude"),
            ]
        }
        (Some(StatusPreset::PiExtension), _) => vec![format!("{AGENT_VARIABLE}=pi")],
        _ => Vec::new(),
    }
}

/// Write the plugin with the status hooks of Claude Code into `directory`, and give where it is.
fn claude_plugin(directory: &Path, program: &str) -> std::io::Result<PathBuf> {
    let plugin = directory.join("claude-hook-plugin/orcxide-status-hooks");
    let manifest = serde_json::json!({
        "name": "orcxide-status-hooks",
        "version": "1.0.0",
        "description": "orcxide agent status hooks",
    });
    let settings: serde_json::Value =
        serde_json::from_str(&claude_settings(program, None)).unwrap_or_default();
    let hooks = serde_json::json!({ "hooks": settings["hooks"] });
    for (file, content) in [
        (".claude-plugin/plugin.json", manifest),
        ("hooks/hooks.json", hooks),
    ] {
        let file = plugin.join(file);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, content.to_string())?;
    }
    Ok(plugin)
}

/// What Claude Code is started with: the words of `env`, and the program that runs them.
///
/// Claude Code refuses its bypass as root, so that, as in Orca, it is started without it there and the terminal says
/// why. Not where a sandbox is declared, nor where the bypass is asked for in another way too.
fn without_root_bypass(
    launch: &Launch,
    mut arguments: Vec<String>,
    root: bool,
    sandbox: impl Fn(&str) -> bool,
) -> (String, Vec<String>) {
    const BYPASS: &str = "--dangerously-skip-permissions";
    let declared = ["IS_SANDBOX", "CLAUDE_CODE_BUBBLEWRAP"]
        .into_iter()
        .any(|name| {
            let given = launch
                .environment
                .iter()
                .any(|(n, v)| n == name && !v.is_empty());
            given || sandbox(name)
        });
    // What is after `--` is what the agent is asked.
    let end = arguments
        .iter()
        .position(|a| a == "--")
        .unwrap_or(arguments.len());
    let options = &arguments[..end];
    let otherwise = options.iter().enumerate().any(|(i, a)| {
        a == "--allow-dangerously-skip-permissions"
            || a == "--permission-mode=bypassPermissions"
            || (a == "--permission-mode"
                && options
                    .get(i + 1)
                    .is_some_and(|next| next == "bypassPermissions"))
    });
    let asked = options.iter().any(|a| a == BYPASS);
    if launch.id != Some("claude") || !root || declared || otherwise || !asked {
        return ("env".to_owned(), arguments);
    }
    let mut at = 0;
    arguments.retain(|argument| {
        at += 1;
        at > end || argument != BYPASS
    });
    let notice = "[orcxide] Claude won't use Full access while it runs as root, so orcxide started it without \
                  --dangerously-skip-permissions, under Claude's own permission default. To stop this notice, choose \
                  another permission for Claude in Settings > Agents.";
    let said = [
        "-c",
        "printf '%s\\n' \"$1\"; shift; exec env \"$@\"",
        "sh",
        notice,
    ];
    let words = said.into_iter().map(str::to_owned).chain(arguments);
    ("sh".to_owned(), words.collect())
}

/// The servers of `launch` that `agent`, started in `directory`, gets.
fn chosen<'a>(
    launch: &'a Launch,
    agent: &'a str,
    directory: Option<&'a Path>,
) -> impl Iterator<Item = &'a McpServer> {
    launch
        .mcp_servers
        .iter()
        .filter(move |server| server.is_for(agent) && server.is_in(directory))
}

/// The variable of `OpenCode` for this run: what the user set for it, with the plugin that `OpenCode` 2 is heard
/// through and the servers of the run added. Nothing when nothing is added.
fn opencode_configuration(
    launch: &Launch,
    status: Option<&Path>,
    directory: Option<&Path>,
    version_2: bool,
) -> Option<String> {
    let agent = launch
        .id
        .filter(|id| matches!(*id, "opencode" | "opencode2"))?;
    let theirs = launch
        .environment
        .iter()
        .find(|(name, _)| name == opencode::CONFIG_VARIABLE)
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var(opencode::CONFIG_VARIABLE).ok());
    let heard = status
        .filter(|_| version_2)
        .and_then(|status| opencode::config(status, theirs.as_deref()));
    let given = heard.as_deref().or(theirs.as_deref());
    bot_tool_agents::opencode(chosen(launch, agent, directory), given, version_2).or(heard)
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
            // Those of its `hooks.json`, once trusted, would tell the same again.
            let trusted = launch.host.is_none()
                && home
                    .as_deref()
                    .is_some_and(crate::agent_trust::codex_hooks_trusted);
            let theirs = home.map_or_default(|home| codex_notify(&home.join("config.toml")));
            let mut arguments = vec!["-c".to_owned(), codex_notify_override(program, &theirs)];
            if !trusted {
                arguments.extend(codex_hook_overrides(program));
            }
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
            arguments: with(Permissions::FullAccess),
            head: 0,
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        };
        super::allow(&mut launch, "claude", Permissions::Own);
        assert_eq!(launch.arguments, with(Permissions::Own));
        super::allow(&mut launch, "claude", Permissions::FullAccess);
        assert_eq!(launch.arguments, with(Permissions::FullAccess));
    }

    #[test]
    fn a_bound_bot_takes_its_projects_servers_and_only_its_owner_hands_it_secrets() {
        let root = std::env::temp_dir().join(format!("orcxide-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bots = orcxide_core::Bots::new(root.join("bots"));
        let settings = orcxide_core::BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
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
            except_directories: Vec::new(),
            only_directories: false,
            off: false,
            ..crate::mcp::McpServer::default()
        };
        let mut launch = super::Launch {
            directory: None,
            id: Some("claude"),
            key: Some("claude".to_owned()),
            name: "Claude".to_owned(),
            program: "claude".into(),
            arguments: Vec::new(),
            head: 0,
            environment: Vec::new(),
            mcp_servers: vec![server("app", "/srv/app"), server("other", "/srv/other")],
            prompt: None,
            host: None,
            custom: None,
        };
        super::for_bot(&mut launch, &bots, &bot, false).expect("told");
        // Its level of effort goes to a new chat, unless the model cannot have it.
        for (effort, given) in [("high", true), ("persistent", false)] {
            let mut chosen = launch.clone();
            chosen.arguments.clear();
            let mut owner = bot.clone();
            owner.settings.effort = Some(effort.to_owned());
            super::for_bot(&mut chosen, &bots, &owner, false).expect("told");
            let named = chosen
                .arguments
                .windows(2)
                .any(|pair| pair == ["--effort", effort]);
            assert_eq!(named, given, "{effort}");
        }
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

    /// The agents of a search path that has `names`.
    fn launches(config: &str, names: &[&str]) -> Vec<super::Launch> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let directory =
            std::env::temp_dir().join(format!("orcxide-launch-{}-{next}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("directory");
        for name in names {
            crate::stand_in::write(directory.join(name), "#!/bin/sh\n");
        }
        let config = crate::config::Config::parse(config).expect("settings");
        let found = super::launches_of(&config.agents, directory.as_os_str());
        let _ = std::fs::remove_dir_all(&directory);
        found
    }

    #[test]
    fn an_agent_of_the_user_is_offered_when_installed_and_takes_its_prompt_as_said() {
        let config = "[[agents.custom]]\nname = \"Hands\"\ncommand = [\"hands\", \"-a\"]\nprompt = \"flag\"\n\
                      prompt_flag = \"-t\"\nenv = { A = \"b\" }\n\
                      [[agents.custom]]\nname = \"Gone\"\ncommand = [\"hands\"]\ndetect = \"not-there\"";
        let found = launches(config, &["hands"]);
        let [launch] = found.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(launch.tab_key().as_deref(), Some("hands"));
        assert_eq!(launch.environment, [("A".to_owned(), "b".to_owned())]);
        assert!(launch.prompt_is_argument("-x"));
        let mut launch = launch.clone();
        launch.prompt = Some("do it".to_owned());
        let options = super::terminal_command(&launch, "orcxide", None, None, None);
        let (_, arguments) = options.command.expect("command");
        assert_eq!(arguments[arguments.len() - 3..], ["-a", "-t", "do it"]);
    }

    #[test]
    fn the_hooks_of_claude_reach_an_agent_of_the_user_as_a_plugin() {
        let config =
            "[[agents.custom]]\nname = \"Work\"\ncommand = [\"work\"]\nstatus = \"claude-hooks\"";
        let found = launches(config, &["work"]);
        let root = std::env::temp_dir().join(format!("orcxide-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let status = root.join("status");
        let options = super::terminal_command(&found[0], "orcxide", Some(&status), None, None);
        let (_, arguments) = options.command.expect("command");
        let plugin = root.join("claude-hook-plugin/orcxide-status-hooks");
        let named = arguments
            .iter()
            .find(|a| a.starts_with("CLAUDE_CODE_PLUGIN_DIRS="))
            .expect("the plugin");
        assert!(named.ends_with(&plugin.display().to_string()), "{named}");
        let hooks = std::fs::read_to_string(plugin.join("hooks/hooks.json")).expect("hooks");
        assert!(hooks.contains("hook working"), "{hooks}");
        assert!(plugin.join(".claude-plugin/plugin.json").is_file());
        // Turned off with the hooks of all agents.
        let off = launches(
            &format!("[agents]\nstatus_hooks = false\n{config}"),
            &["work"],
        );
        let options = super::terminal_command(&off[0], "orcxide", Some(&status), None, None);
        let (_, arguments) = options.command.expect("command");
        assert!(
            !arguments
                .iter()
                .any(|a| a.starts_with("CLAUDE_CODE_PLUGIN_DIRS="))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_disabled_agent_is_not_offered() {
        let both = launches("", &["claude", "codex"]);
        assert_eq!(both.len(), 2);
        let one = launches("[agents]\ndisabled = [\"codex\"]", &["claude", "codex"]);
        assert_eq!(
            one.iter().map(|l| l.id).collect::<Vec<_>>(),
            [Some("claude")]
        );
    }

    #[test]
    fn a_command_of_the_user_takes_the_place_of_the_program() {
        let config =
            "[agents.settings.kiro]\ncommand = \"wrap 'kiro cli'\"\npermissions = \"yolo\"";
        let found = launches(config, &["wrap"]);
        assert_eq!(found.len(), 1);
        assert!(found[0].program.ends_with("wrap"));
        assert_eq!(
            found[0].arguments,
            ["kiro cli", "chat", "--tui", "--trust-all-tools"]
        );
        let mut launch = found[0].clone();
        super::allow(&mut launch, "kiro", Permissions::Own);
        assert_eq!(launch.arguments, ["kiro cli", "chat", "--tui"]);
        super::allow(&mut launch, "kiro", Permissions::FullAccess);
        assert_eq!(launch.arguments[3], "--trust-all-tools");
        // Where it cannot be run, there is nothing to offer.
        assert_eq!(launches(config, &["kiro-cli"]), Vec::new());
    }

    #[test]
    fn a_new_session_gets_the_model_and_effort_of_its_agent() {
        let config = "[agents.settings.codex]\nmodel = \"gpt-5.5\"\neffort = \"high\"";
        let agents = crate::config::Config::parse(config)
            .expect("settings")
            .agents;
        let plain = launches(config, &["codex"]).remove(0);
        let started = |arguments: &[&str]| {
            let mut launch = plain.clone();
            launch.arguments = arguments.iter().map(|&a| a.to_owned()).collect();
            super::for_new_session(&mut launch, &agents);
            launch.arguments
        };
        assert_eq!(
            started(&[]),
            ["-m", "gpt-5.5", "-c", "model_reasoning_effort=high"]
        );
        // What is named already stays, and nothing goes after a `--`.
        assert_eq!(started(&["-m", "other"]), ["-m", "other"]);
        assert_eq!(
            started(&["--", "-m"]),
            [
                "-m",
                "gpt-5.5",
                "-c",
                "model_reasoning_effort=high",
                "--",
                "-m"
            ]
        );
        let too_much = config.replace("high", "ultra");
        let agents = crate::config::Config::parse(&too_much)
            .expect("settings")
            .agents;
        let mut launch = plain.clone();
        launch.arguments.clear();
        super::for_new_session(&mut launch, &agents);
        assert_eq!(launch.arguments, ["-m", "gpt-5.5"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_tools_of_a_bot_reach_the_other_agents_each_in_its_way() {
        let root = std::env::temp_dir().join(format!("orcxide-given-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let stand_in = |name: &str, help: &str| {
            let path = root.join(name);
            crate::stand_in::write(&path, &format!("#!/bin/sh\necho '{help}'\n"));
            path
        };
        let new = stand_in("new", "--additional-mcp-config --mcp-config 1.19.0");
        let old = stand_in("old", "0.1.0");
        let status = root.join("t.status");
        let started = |id: &'static str, program: &std::path::Path| {
            let launch = super::Launch {
                directory: None,
                id: Some(id),
                key: Some(id.to_owned()),
                name: id.to_owned(),
                program: program.into(),
                arguments: Vec::new(),
                head: 0,
                environment: Vec::new(),
                mcp_servers: vec![crate::mcp::McpServer {
                    name: "mine".into(),
                    url: Some("https://example.com/mcp".into()),
                    agents: crate::bot_tool_agents::AGENTS.map(str::to_owned).to_vec(),
                    ..crate::mcp::McpServer::default()
                }],
                prompt: None,
                host: None,
                custom: None,
            };
            let options = super::terminal_command(&launch, "orcxide", Some(&status), None, None);
            options.command.expect("a command").1.join("\n")
        };
        assert!(started("copilot", &new).contains("--additional-mcp-config\n{\"mcpServers\""));
        assert!(started("amp", &new).contains("--mcp-config\n{\"mine\""));
        // One that does not know the flag would not start with it.
        assert!(!started("copilot", &old).contains("--additional-mcp-config"));
        assert!(!started("amp", &old).contains("--mcp-config"));
        let opencode = started("opencode", &new);
        assert!(opencode.contains("OPENCODE_CONFIG_CONTENT="), "{opencode}");
        assert!(opencode.contains("\"type\":\"remote\""), "{opencode}");
        let pi = started("pi", &new);
        assert!(pi.contains("ORCXIDE_PI_MCP_SERVERS={\"mine\""), "{pi}");
        assert!(pi.contains("--extension\n"), "{pi}");
        assert!(!started("aider", &new).contains("example.com"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn claude_is_not_given_its_bypass_as_root() {
        let claude = AGENTS.iter().find(|a| a.id == "claude").expect("claude");
        let mut launch = super::Launch {
            directory: None,
            id: Some("claude"),
            key: Some("claude".to_owned()),
            name: claude.name.to_owned(),
            program: "claude".into(),
            arguments: Vec::new(),
            head: 0,
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        };
        let words = || {
            [
                "A=1",
                "claude",
                "--dangerously-skip-permissions",
                "--",
                "--dangerously-skip-permissions",
            ]
            .map(str::to_owned)
            .to_vec()
        };
        let started = |launch: &super::Launch, root, sandbox: bool| {
            super::without_root_bypass(launch, words(), root, |_| sandbox)
        };
        let (program, arguments) = started(&launch, true, false);
        assert_eq!(program, "sh");
        assert_eq!(
            arguments[arguments.len() - 4..],
            ["A=1", "claude", "--", "--dangerously-skip-permissions"]
        );
        assert!(arguments[3].contains("runs as root"), "{arguments:?}");
        assert_eq!(started(&launch, false, false), ("env".to_owned(), words()));
        assert_eq!(started(&launch, true, true), ("env".to_owned(), words()));
        launch
            .environment
            .push(("IS_SANDBOX".to_owned(), "1".to_owned()));
        assert_eq!(started(&launch, true, false), ("env".to_owned(), words()));
    }
}
