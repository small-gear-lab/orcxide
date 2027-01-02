//! `orcxide agent ...`: start agents in terminals of the daemon, and follow them.

pub mod conversations;

use crate::reader::Reader;
use std::fs;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use orcxide_core::{Places, Registry, Roots};
use orcxide_protocol::{RuntimeDirectory, runtime_directory};
use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec, worktree_path};
use super::orchestration::model_arguments;
use super::terminal::{self, SIZE};
use super::usage;
use crate::backend::{Backend, Client};
use crate::config::disabled_agent;
use crate::config::{AgentsConfig, Config, Surface};
use crate::folder_trust::ClaudeHome;
use crate::launch::{Launch, for_new_session, launches_of, terminal_command};
use crate::requests::Asked;

/// What the commands act on; tests give their own.
pub struct Context {
    pub client: Client,
    pub directory: RuntimeDirectory,
    pub launches: Vec<Launch>,
    /// Says which account a new session gets.
    pub agents: AgentsConfig,
    /// The program that the hooks of the agents run.
    pub program: String,
    pub roots: Option<Roots>,
    /// Where workspaces are trusted for Claude Code, and the projects they are of.
    pub trusting: Option<(ClaudeHome, PathBuf)>,
}

impl Context {
    pub fn of_user() -> Result<Self, String> {
        let config = Config::load()?;
        let search = std::env::var_os("PATH").unwrap_or_default();
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        Ok(Self {
            client: Backend::daemon()?,
            directory: runtime_directory().ok_or("there is no runtime directory")?,
            launches: launches_of(&config.agents, &search),
            agents: config.agents,
            program: program.to_string_lossy().into_owned(),
            roots: Roots::of_user(),
            trusting: ClaudeHome::of_user().zip(Places::of_user().map(|places| places.registry)),
        })
    }

    /// One file for each agent that was started from here, named after its terminal.
    fn records(&self) -> PathBuf {
        self.directory.path().join("agents")
    }

    /// Where the agent of the terminal `id` of this daemon reports.
    pub(super) fn status_file(&self, id: u64) -> Option<PathBuf> {
        self.record(id)?["status"].as_str().map(PathBuf::from)
    }

    /// Terminals are numbered anew by every daemon; this tells one daemon from the next.
    pub(super) fn daemon(&self) -> u128 {
        fs::metadata(self.directory.socket())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos())
    }

    /// What was written down about the agent of a terminal of this daemon.
    fn record(&self, id: u64) -> Option<Value> {
        let text = fs::read_to_string(self.records().join(id.to_string())).ok()?;
        let record: Value = serde_json::from_str(&text).ok()?;
        (record["daemon"] == json!(self.daemon().to_string())).then_some(record)
    }
}

/// The first word of what the hooks wrote.
fn state(record: &Value) -> String {
    let written = record["status"]
        .as_str()
        .and_then(|file| fs::read_to_string(file).ok())
        .unwrap_or_default();
    let mut words = written.split_whitespace();
    match (words.next(), words.next()) {
        (Some("exited"), Some("0")) => "done".to_owned(),
        (Some("exited"), _) => "failed".to_owned(),
        (word, _) => word.unwrap_or("running").to_owned(),
    }
}

/// The name and state of the agent that was started in a terminal, when one was.
pub(super) fn reported(context: &Context, id: u64) -> Option<(String, String)> {
    let record = context.record(id)?;
    let name = record["name"].as_str()?.to_owned();
    Some((name, state(&record)))
}

pub fn run(
    context: &Context,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let list: Vec<&str> = words.iter().map(String::as_str).collect();
    match list[..] {
        ["start", ref options @ ..] => start_in(context, here, options, |_| Ok(()), out),
        ["ps"] => ps(context, as_json, out),
        ["wait", id, ref options @ ..] => wait(context, id, options, out),
        ["send", id, ..] => {
            // What is said to an agent is not to be run by the shell that it left.
            terminal::read_by_agent(&context.client, &reader(context), terminal::number(id)?)?;
            terminal::run(&context.client, here, words, as_json, out)
        }
        ["send" | "read", ..] => terminal::run(&context.client, here, words, as_json, out),
        _ => Err(usage()),
    }
}

/// Who reads for the agents of these commands.
pub(super) fn reader(context: &Context) -> Reader {
    Reader::new(&context.agents, &context.program, None)
}

/// Whether an agent is what reads the terminal.
pub(super) fn is_read(context: &Context, id: u64) -> bool {
    terminal::read_by_agent(&context.client, &reader(context), id).is_ok()
}

/// Whether the agent of a terminal that was started from here has ended its turn.
pub(super) fn is_done(context: &Context, id: u64) -> bool {
    let alive = context.client.sessions().is_ok_and(|all| all.contains(&id));
    alive && context.record(id).is_some_and(|r| state(&r) == "done")
}

/// The state of the agent of a terminal that was started from here.
pub(super) fn state_of(context: &Context, id: u64) -> Option<String> {
    context.record(id).map(|record| state(&record))
}

/// The file in which the agent of a terminal that was started from here reports.
pub(super) fn status_file(context: &Context, id: u64) -> Option<PathBuf> {
    let record = context.record(id)?;
    record["status"].as_str().map(PathBuf::from)
}

/// Whether the program of the agent has ended, whatever it ended with.
pub(super) fn has_exited(context: &Context, id: u64) -> bool {
    let file = context
        .record(id)
        .and_then(|r| r["status"].as_str().map(PathBuf::from));
    file.and_then(|file| fs::read_to_string(file).ok())
        .is_some_and(|text| text.starts_with("exited"))
}

/// The name and folder of the agent of a terminal that was started from here.
pub(super) fn described(context: &Context, id: u64) -> Option<(String, String)> {
    let record = context.record(id)?;
    let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
    Some((text("name"), text("directory")))
}

/// Give a prompt to an agent that runs.
pub(super) fn give(context: &Context, id: u64, prompt: &str) -> Result<(), String> {
    terminal::enter_for_agent(&context.client, &reader(context), id, prompt)
}

/// Press `keys` in the dialog that an agent shows.
pub(super) fn press(context: &Context, id: u64, keys: &[u8]) -> Result<(), String> {
    terminal::press_for_agent(&context.client, &reader(context), id, keys)
}

/// Give the first prompt to an agent that takes none on its command line, once it waits for input.
pub(super) fn give_when_ready(context: &Context, id: u64, prompt: &str) -> Result<(), String> {
    terminal::enter_when_ready(&context.client, &reader(context), id, prompt)
}

/// Stop the turn of an agent that runs, as Escape does.
pub(super) fn interrupt(context: &Context, id: u64) -> Result<(), String> {
    terminal::press_for_agent(&context.client, &reader(context), id, b"\x1b")?;
    // `OpenCode` asks to be told twice; together the two would be one other key.
    if described(context, id).is_some_and(|(name, _)| name == "opencode") {
        std::thread::sleep(Duration::from_millis(100));
        terminal::press_for_agent(&context.client, &reader(context), id, b"\x1b")?;
    }
    Ok(())
}

/// `agent start NAME [--cwd DIR] [-- ARGS...]`; writes the number of the terminal.
pub(super) fn start_in(
    context: &Context,
    here: &Path,
    words: &[&str],
    adjust: impl FnOnce(&mut Launch) -> Result<(), String>,
    out: &mut impl Write,
) -> Result<(), String> {
    let [name, options @ ..] = words else {
        return Err(usage());
    };
    let name = *name;
    let (directory, rest) = match options {
        ["--cwd", directory, rest @ ..] => (here.join(directory), rest),
        rest => (here.to_owned(), rest),
    };
    let added = match rest {
        [] => &[],
        ["--", added @ ..] => added,
        _ => return Err(usage()),
    };
    let mut launch = context
        .launches
        .iter()
        .find(|l| l.key.as_deref() == Some(name) || l.name == name)
        .cloned()
        .ok_or_else(|| {
            if context.agents.enabled(name) {
                format!("{name:?} is not installed: see `orcxide agent installed`")
            } else {
                disabled_agent(name)
            }
        })?;
    // A conversation that goes on stays with the sign-in it was had with.
    if !added.iter().any(|a| ["--resume", "resume"].contains(a)) {
        for_new_session(&mut launch, &context.agents);
    }
    launch.arguments.extend(added.iter().map(|&a| a.to_owned()));
    adjust(&mut launch)?;
    // One that speaks the protocol has no interface of its own to start.
    if context
        .agents
        .acp
        .iter()
        .any(|a| launch.id == Some(a.id.as_str()))
    {
        crate::acp::into_chat(&mut launch, &context.agents, &context.program);
    }
    trust_folder(context, &launch, &directory);
    share_with_account(context, &launch);
    give_hooks(context, &mut launch);
    trust_hooks(context, &launch);

    let records = context.records();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&records)
        .map_err(|error| error.to_string())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?;
    let status = records.join(format!("status-{}", now.as_nanos()));
    fs::write(&status, "running").map_err(|error| error.to_string())?;
    let options = terminal_command(
        &launch,
        &context.program,
        Some(&status),
        Some(directory.clone()),
        context.roots.as_ref(),
    );
    let (_, id) = context
        .client
        .spawn(options, None, SIZE)
        .map_err(|error| error.to_string())?;
    let record = json!({
        "name": launch.name,
        "directory": directory,
        "status": status,
        "daemon": context.daemon().to_string(),
    });
    fs::write(records.join(id.to_string()), record.to_string())
        .map_err(|error| error.to_string())?;
    writeln!(out, "{id}").map_err(|error| error.to_string())
}

/// Before an agent of an account starts, so that it finds what the account shares.
fn share_with_account(context: &Context, launch: &Launch) {
    if let Some(places) = crate::agent_hooks::Places::of_user().filter(|_| !cfg!(test)) {
        crate::account_kinds::hooks_of_account(&places, launch, &context.agents);
    }
    let Some(sharing) = crate::account_sharing::Sharing::of_user() else {
        return;
    };
    let started = context.agents.accounts.iter().filter(|account| {
        crate::config::Account::variable(&account.agent).is_some_and(|variable| {
            let mut set = launch.environment.iter();
            set.any(|(name, value)| name == variable && Path::new(value) == account.directory)
        })
    });
    for account in started {
        for warning in sharing.prepare(account, context.agents.codex_share_history) {
            eprintln!("orcxide: account sharing: {warning}");
        }
    }
}

/// Give the agent that is about to start its hooks or its plugin, which the window may not have done for it.
fn give_hooks(context: &Context, launch: &mut Launch) {
    let without = context.agents.without_hooks();
    let off = !context.agents.status_hooks
        || (launch.id).is_some_and(|id| without.iter().any(|d| d == id));
    // Nothing of the user is touched in tests.
    if off || context.trusting.is_none() {
        return;
    }
    if let Some(places) = crate::agent_hooks::Places::of_user()
        && let Err(error) = crate::agent_hooks::give_to(&places, launch)
    {
        eprintln!("orcxide: hooks: {error}");
    }
}

/// Have the hooks of orcxide run by the Codex that is about to start.
fn trust_hooks(context: &Context, launch: &Launch) {
    let off = !context.agents.status_hooks
        || context
            .agents
            .without_hooks()
            .iter()
            .any(|id| id == "codex");
    // Nothing of the user is looked for in tests, which have no trust to give either.
    if launch.id != Some("codex") || launch.host.is_some() || off || context.trusting.is_none() {
        return;
    }
    if let Some(places) = crate::agent_hooks::Places::of_user() {
        let home = crate::agent_trust::codex_home(&places, &launch.environment);
        if let Err(error) = crate::agent_trust::trust_codex_hooks(&places, &home) {
            eprintln!("orcxide: Codex hooks: {error}");
        }
    }
}

/// Say that the workspace Claude Code starts in is trusted, when its project wants that.
fn trust_folder(context: &Context, launch: &Launch, directory: &Path) {
    let Some((claude, registry)) = &context.trusting else {
        return;
    };
    let Some(id) = launch.id else {
        return;
    };
    if !context.agents.trust_folders {
        return;
    }
    let directory = launch.directory.as_deref().unwrap_or(directory);
    let trusted = Registry::load(registry.clone())
        .map_err(|error| error.to_string())
        .and_then(|registry| {
            let projects = registry.repositories();
            crate::agent_trust::before_start(claude, id, projects, &launch.environment, directory)
        });
    // Claude Code asks then.
    if let Err(error) = trusted {
        eprintln!("orcxide: folder trust: {error}");
    }
}

fn ps(context: &Context, as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let sessions = context
        .client
        .sessions()
        .map_err(|error| error.to_string())?;
    let found: Vec<(u64, Value)> = sessions
        .into_iter()
        .filter_map(|id| Some((id, context.record(id)?)))
        .collect();
    if as_json {
        let list: Vec<_> = found
            .iter()
            .map(|(id, r)| {
                json!({"id": id, "name": r["name"], "directory": r["directory"], "state": state(r)})
            })
            .collect();
        return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
    }
    found
        .iter()
        .try_for_each(|(id, r)| {
            let name = r["name"].as_str().unwrap_or_default();
            let directory = r["directory"].as_str().unwrap_or_default();
            writeln!(out, "{id}\t{name}\t{}\t{directory}", state(r))
        })
        .map_err(|error| error.to_string())
}

/// Wait until the agent no longer works, and print its state.
fn wait(context: &Context, id: &str, options: &[&str], out: &mut impl Write) -> Result<(), String> {
    let id: u64 = id.parse().map_err(|_| usage())?;
    let limit = match options {
        [] => None,
        ["--timeout", seconds] => {
            let seconds = seconds.parse().map_err(|_| usage())?;
            Some(Instant::now() + Duration::from_secs(seconds))
        }
        _ => return Err(usage()),
    };
    let record = context
        .record(id)
        .ok_or("no agent was started in this terminal from here")?;
    loop {
        let state = state(&record);
        if matches!(state.as_str(), "done" | "failed" | "waiting") {
            return writeln!(out, "{state}").map_err(|error| error.to_string());
        }
        let sessions = context
            .client
            .sessions()
            .map_err(|error| error.to_string())?;
        if !sessions.contains(&id) {
            return Err("its terminal is closed".to_owned());
        }
        if limit.is_some_and(|limit| Instant::now() > limit) {
            return Err("timed out".to_owned());
        }
        thread::sleep(Duration::from_millis(200));
    }
}

pub const SPECS: &[Spec] = &[Spec {
    path: "agent launch",
    summary: "Start an agent in an existing workspace",
    usage: "agent launch --agent <id> [--worktree <selector>] [--prompt <text>] [--model <id>] [--effort <level>] [--surface chat|terminal] [--focus] [--json]",
    flags: "agent worktree prompt model effort surface focus",
    switches: "focus",
    notes: &[
        "--worktree defaults to the workspace of the current directory, else to the directory itself.",
        "--model takes a model id of claude or codex and --effort a reasoning effort for it; --effort requires --model.",
        "The agent starts in a terminal of the daemon, as a chat or with its own interface, as your setting for it says.",
        "--surface chat|terminal picks for this launch instead of your setting. --surface chat is refused before anything starts when the agent cannot open as a chat.",
        "The tab opens without switching focus; pass --focus to switch to it.",
    ],
    examples: &["orcxide agent launch --agent codex --prompt \"Write the design doc\" --json"],
    run: |call| launch(&Context::of_user().map_err(Failure::runtime)?, call),
    ..SPEC
}];

fn launch(context: &Context, call: &Call) -> Result<Reply, Failure> {
    let agent = call.required("agent")?;
    let (model, effort) = (call.optional("model"), call.optional("effort"));
    if effort.is_some() && model.is_none() {
        return Err(Failure::argument("--effort requires --model."));
    }
    let surface = surface(call)?;
    let directory = match call.optional("worktree") {
        Some(selector) => worktree_path(call.here, selector)?,
        None => call.here.to_owned(),
    };
    let prompt = call.optional("prompt").map(str::to_owned);
    let (handle, chat) = launch_in(context, &directory, agent, surface, prompt, model, effort)?;
    show(
        crate::requests::socket().as_deref(),
        call,
        &handle,
        &directory,
    );
    Ok(Reply {
        result: json!({"outcome": {"kind": "terminal", "terminal": handle},
            "worktreePath": directory}),
        text: if chat {
            format!("Started {agent} as a chat: {handle}")
        } else {
            format!("Started {agent} in a terminal: {handle}")
        },
    })
}

/// Give the terminal of a launched agent a tab of the open window; without one it has none.
fn show(socket: Option<&Path>, call: &Call, handle: &str, directory: &Path) {
    let (Some(socket), Ok(session)) = (socket, terminal::number(handle)) else {
        return;
    };
    let workspace = worktree_path(directory, "current").ok();
    let _ = crate::requests::tell(
        socket,
        &Asked::Tab {
            session,
            workspace,
            title: None,
            focus: call.has("focus"),
        },
    );
}

/// What `--surface` asks for: none leaves it to the setting of the user.
pub fn surface(call: &Call) -> Result<Option<Surface>, Failure> {
    match call.optional("surface") {
        None => Ok(None),
        Some("terminal") => Ok(Some(Surface::Terminal)),
        Some("chat") => Ok(Some(Surface::Chat)),
        Some(_) => Err(Failure::argument("--surface is chat or terminal.")),
    }
}

/// Make `launch` that of a chat, when `surface` or else the setting of the user asks for one and the agent can be one.
/// False when `surface` asked for a chat that it cannot be.
fn into_surface(
    launch: &mut Launch,
    agents: &AgentsConfig,
    program: &str,
    surface: Option<Surface>,
) -> bool {
    let Some(id) = launch.id else {
        return surface != Some(Surface::Chat);
    };
    // One that only speaks the protocol has no interface of its own, whatever is asked.
    let only_chat = agents.acp.iter().any(|a| a.id == id);
    match surface {
        Some(Surface::Terminal) if !only_chat => true,
        Some(Surface::Chat) => {
            let mut chats = agents.clone();
            chats.default_surface = Surface::Chat;
            chats.settings.entry(id.to_owned()).or_default().surface = None;
            crate::acp::into_chat(launch, &chats, program);
            crate::acp::is_chat(launch) || crate::structured::is_chat(launch)
        }
        _ => {
            crate::acp::into_chat(launch, agents, program);
            true
        }
    }
}

/// Start `agent` in `directory`: the handle of its terminal, and whether it is a chat there.
pub fn launch_in(
    context: &Context,
    directory: &Path,
    agent: &str,
    surface: Option<Surface>,
    prompt: Option<String>,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(String, bool), Failure> {
    let chosen = model
        .map(|model| model_arguments(agent.split(':').next().unwrap_or(agent), model, effort))
        .transpose()?
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut chat = false;
    let adjust = |launch: &mut Launch| {
        launch.arguments.extend(chosen);
        launch.prompt = prompt;
        if !into_surface(launch, &context.agents, &context.program, surface) {
            return Err(format!("Agent {agent} cannot open as a chat here."));
        }
        chat = crate::acp::is_chat(launch) || crate::structured::is_chat(launch);
        // What is not taken as a prompt is given to it as arguments: nothing can be pasted from here.
        if !chat
            && let Some(prompt) = launch.prompt.clone()
            && !launch.prompt_is_argument(&prompt)
        {
            launch.arguments.extend(["--".to_owned(), prompt]);
        }
        Ok(())
    };
    start_in(context, directory, &[agent], adjust, &mut out)
        .map_err(|error| Failure::new("agent_launch_failed", error))?;
    let id = String::from_utf8_lossy(&out).trim().to_owned();
    Ok((format!("term_{id}"), chat))
}

#[cfg(test)]
mod tests {
    use orcxide_core::Places;
    use orcxide_protocol::{ClientMessage, ConnectError, Frame, write_frame};

    use super::*;

    fn echoer() -> Launch {
        Launch {
            directory: None,
            id: None,
            key: None,
            name: "echoer".to_owned(),
            program: PathBuf::from("echo"),
            arguments: vec!["heard".to_owned()],
            head: 0,
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        }
    }

    #[test]
    fn claude_code_and_codex_are_chats_when_asked_and_another_only_over_the_protocol() {
        let agents = AgentsConfig::default();
        let chosen = |id: &'static str, surface| {
            let mut launch = Launch {
                id: Some(id),
                arguments: Vec::new(),
                ..echoer()
            };
            let able = into_surface(&mut launch, &agents, "orcxide", surface);
            (able, launch.arguments.first().cloned())
        };
        assert_eq!(
            chosen("claude", Some(Surface::Chat)),
            (true, Some("structured".to_owned()))
        );
        assert_eq!(chosen("claude", Some(Surface::Terminal)), (true, None));
        assert!(!chosen("aider", Some(Surface::Chat)).0);
    }

    #[test]
    fn an_agent_is_started_followed_and_waited_for() {
        let path = std::env::temp_dir().join(format!("orcxide-agent-{}", std::process::id()));
        let directory = RuntimeDirectory::new(path.clone());
        let places = Places {
            registry: path.join("registry.json"),
            worktrees: path.join("worktrees"),
        };
        let served = directory.clone();
        let daemon = thread::spawn(move || orcxide_daemon::serve(&served, places));
        let deadline = Instant::now() + Duration::from_secs(10);
        let client = loop {
            match Client::connect(&directory) {
                Ok(client) => break client,
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        let context = Context {
            client,
            directory: directory.clone(),
            trusting: None,
            agents: AgentsConfig::default(),
            launches: vec![echoer()],
            // Stands in for this program, which the wrapper calls when the agent ends.
            program: "true".to_owned(),
            roots: None,
        };
        let ask = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            run(&context, Path::new("/"), &words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        let installed = conversations::installed_of(&context.launches, "echoer");
        assert_eq!(installed.text, format!("{:<20} echoer (default)", "echoer"));
        assert!(ask(&["start", "nobody"]).is_err());
        let id = ask(&["start", "echoer", "--", "this"]).expect("start");
        let id = id.trim();
        // Its agent has ended: what is said to it would be run by the shell.
        assert_eq!(
            ask(&["send", id, "rm -r ."]),
            Err(format!(
                "Terminal term_{id} is not running a recognized agent. Nothing was sent."
            ))
        );
        assert!(
            ask(&["ps"])
                .expect("ps")
                .starts_with(&format!("{id}\techoer\t"))
        );
        // Nothing runs the hooks here: what they would write is written for them.
        let record = context.record(id.parse().expect("number")).expect("record");
        let status = record["status"].as_str().expect("file");
        assert_eq!(
            ask(&["wait", id, "--timeout", "0"]),
            Err("timed out".to_owned())
        );
        fs::write(status, "exited 0").expect("write");
        assert_eq!(ask(&["wait", id]).expect("wait"), "done\n");
        assert!(ask(&["wait", "999"]).is_err());

        let call = |words: &[&str]| super::super::orca::test_call("agent launch", &path, words);
        let started = |words: &[&str]| launch(&context, &call(words)).map(|reply| reply.text);
        let said = started(&["--agent", "echoer", "--prompt", "look"]).expect("launch");
        assert!(
            said.starts_with("Started echoer in a terminal: term_"),
            "{said}"
        );
        assert!(started(&["--agent", "nobody"]).is_err());
        assert!(started(&["--agent", "echoer", "--effort", "high"]).is_err());
        assert!(started(&["--agent", "echoer", "--surface", "chat"]).is_err());
        assert!(started(&["--agent", "echoer", "--model", "x"]).is_err());

        let mut stream = orcxide_protocol::connect(&directory).expect("connect");
        write_frame(&mut stream, &Frame::message(&ClientMessage::Stop)).expect("stop");
        daemon.join().expect("thread").expect("serve");
        let _ = std::fs::remove_dir_all(&path);
    }
}
