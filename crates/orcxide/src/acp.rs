// When an agent opens as a chat over the protocol rather than as its own program follows Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/agent-launch/permissions/agent-chat-permission-support.ts
//   src/main/acp/launch/acp-launch-command.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The chats of the agents that are driven over the Agent Client Protocol: `orcxide acp AGENT` runs one in a
//! terminal of the daemon, so that it lives on as the other agents do, and the chat view shows its record.

mod bridge;
pub mod input;
pub mod naming;
pub mod probe;
mod specs;
mod steering;
mod subagents;
#[cfg(test)]
mod tests;

use std::io::{self, BufRead as _, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::thread;

use orcxide_core::{AGENTS, Permissions, add_resume_arguments};

pub use bridge::{choices, commands, marker};
pub use specs::spec_of;

use crate::config::{AgentsConfig, Config, CustomAcpAgent, Surface};
use crate::i18n::tr;
use crate::launch::{Launch, permissions_of};
use crate::status::{CHAT_VARIABLE, FILE_VARIABLE};
use crate::structured::compaction;
use bridge::{Bridge, Start};
use input::{Input, Reader};

/// The subcommand of the program that runs a chat.
pub const COMMAND: &str = "acp";

/// Whether `launch` is a chat over the protocol.
pub fn is_chat(launch: &Launch) -> bool {
    launch.arguments.first().is_some_and(|a| a == COMMAND)
        && launch.arguments.get(1).map(String::as_str) == launch.id
}

/// Make the launch of an agent into that of its chat over the protocol, when new agents open as chats and the agent
/// is driven that way. What runs it is this program, `orcxide`.
pub fn into_chat(launch: &mut Launch, agents: &AgentsConfig, orcxide: &str) {
    // Claude Code has a protocol of its own.
    crate::structured::into_chat(launch, agents, orcxide);
    if launch.host.is_some() || is_chat(launch) {
        return;
    }
    // One of the user that speaks the protocol has no other interface.
    let own = launch
        .id
        .and_then(|id| agents.acp.iter().find(|a| a.id == id));
    if let Some(own) = own {
        let settings = agents.settings.get(&own.id);
        let permissions = settings.and_then(|s| s.permissions);
        let permissions = permissions.unwrap_or(agents.permissions);
        // With modes of its own it is held by them: nothing is allowed for it and no flag is added.
        let modes = own.permission_modes.as_ref();
        let full_access = modes.is_none() && permissions == Permissions::FullAccess;
        let mut added = launch.arguments.clone();
        if full_access {
            let flags = own.full_access_args.iter();
            added.extend(flags.map(|a| crate::custom_agents::from_home(a)));
        }
        let mode = modes.filter(|_| permissions != Permissions::Own);
        wrap(launch, orcxide, &own.id, full_access, None, added);
        if let Some(modes) = mode {
            // Before the agent's command, with the other words for this program.
            let at = 2;
            let told = modes.of(permissions).map_or_else(
                || vec!["--mode-missing".to_owned()],
                |id| vec!["--mode".to_owned(), id.to_owned()],
            );
            launch.arguments.splice(at..at, told);
        }
        return;
    }
    let Some(agent) = launch.id.and_then(|id| AGENTS.iter().find(|a| a.id == id)) else {
        return;
    };
    if agents.surface_of(agent.id) != Surface::Chat {
        return;
    }
    let Some(spec) = spec_of(agent.id) else {
        return;
    };
    // The words of the command of the user stay; what starts the interface of the agent does not.
    let own = launch
        .head
        .saturating_sub(agent.launch(Permissions::Own).0.len());
    let words = launch.arguments[..own.min(launch.arguments.len())].to_vec();
    let full_access = permissions_of(agents, agent, &words) == Permissions::FullAccess;
    let settings = agents.settings.get(agent.id);
    let model = settings
        .and_then(|s| s.model.clone())
        .filter(|m| !m.is_empty());
    let mut added = words;
    added.extend(spec.arguments(full_access));
    wrap(launch, orcxide, agent.id, full_access, model, added);
}

/// Make `launch` that of this program, which talks with the agent that `words` are given to.
fn wrap(
    launch: &mut Launch,
    orcxide: &str,
    agent: &str,
    full_access: bool,
    model: Option<String>,
    words: Vec<String>,
) {
    let mut arguments = vec![COMMAND.to_owned(), agent.to_owned()];
    if full_access {
        arguments.push("--full-access".to_owned());
    }
    if let Some(model) = model {
        arguments.extend(["--model".to_owned(), model]);
    }
    if let Some(prompt) = launch.prompt.take() {
        arguments.extend(["--prompt".to_owned(), prompt]);
    }
    arguments.push("--".to_owned());
    arguments.push(launch.program.to_string_lossy().into_owned());
    arguments.extend(words);
    launch.arguments = arguments;
    launch.head = launch.arguments.len();
    launch.program = PathBuf::from(orcxide);
    // The protocol has its own way of giving them, which is not built.
    launch.mcp_servers = Vec::new();
}

/// Have `launch` go on with the conversation `session`: as a chat again when it was one, which its record says, and
/// else in the agent's own interface.
pub fn resume_in(
    launch: &mut Launch,
    agents: &AgentsConfig,
    orcxide: &str,
    agent: &str,
    session: &str,
) {
    if crate::structured::resume_in(launch, orcxide, agent, session) {
        return;
    }
    let kind = agent.split(':').next().unwrap_or(agent);
    let recorded = agents.acp.iter().any(|a| a.id == kind)
        || records().is_some_and(|records| {
            records
                .join(kind)
                .join(format!("{session}.jsonl"))
                .is_file()
        });
    if recorded {
        let mut chats = agents.clone();
        chats.default_surface = Surface::Chat;
        chats.settings.entry(kind.to_owned()).or_default().surface = None;
        into_chat(launch, &chats, orcxide);
    }
    if is_chat(launch) {
        let words = ["--continue".to_owned(), session.to_owned()];
        launch.arguments.splice(2..2, words);
        launch.head += 2;
    } else {
        add_resume_arguments(&mut launch.arguments, agent, session);
    }
}

/// Where the records of the chats are kept.
fn records() -> Option<PathBuf> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let state = variable("XDG_STATE_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".local/state")))?;
    Some(state.join("orcxide/chats"))
}

/// The agent of the user of this id, as the configuration has it.
fn own(id: &str) -> Option<CustomAcpAgent> {
    let agents = Config::load().ok()?.agents.acp;
    agents.into_iter().find(|agent| agent.id == id)
}

/// What `orcxide acp` was asked for: how to start, and the command of the agent.
fn asked(words: &[String]) -> Option<(Start, Vec<String>)> {
    let end = words.iter().position(|word| word == "--")?;
    let (options, command) = (&words[..end], &words[end + 1..]);
    let mut options = options.iter();
    let mut start = Start {
        agent: options.next()?.clone(),
        ..Start::default()
    };
    start.login = match spec_of(&start.agent) {
        Some(spec) => spec.login.to_owned(),
        None => own(&start.agent)?.login,
    };
    while let Some(option) = options.next() {
        match option.as_str() {
            "--full-access" => start.full_access = true,
            "--mode" => start.mode = Some(options.next()?.clone()),
            "--mode-missing" => start.mode = Some(String::new()),
            "--model" => start.model = Some(options.next()?.clone()),
            "--continue" => start.resume = Some(options.next()?.clone()),
            "--prompt" => start.prompt = Some(options.next()?.clone()),
            _ => return None,
        }
    }
    (!command.is_empty()).then(|| (start, command.to_vec()))
}

/// The terminal gives each key as it is pressed, without showing it, while this is held.
pub struct Raw(Option<rustix::termios::Termios>);

impl Raw {
    pub fn new() -> Self {
        use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
        let before = tcgetattr(io::stdin()).ok();
        if let Some(before) = &before {
            let mut raw = before.clone();
            raw.local_modes -= LocalModes::ICANON | LocalModes::ECHO;
            let _ = tcsetattr(io::stdin(), OptionalActions::Now, &raw);
            // Pastes are to be marked, so that their line ends send nothing.
            print!("\x1b[?2004h");
            let _ = io::stdout().flush();
        }
        Self(before)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        if let Some(before) = &self.0 {
            print!("\x1b[?2004l");
            let _ = io::stdout().flush();
            let _ = rustix::termios::tcsetattr(
                io::stdin(),
                rustix::termios::OptionalActions::Now,
                before,
            );
        }
    }
}

enum Event {
    Typed(Vec<Input>),
    Agent(serde_json::Value),
    Gone,
}

/// Talk with the agent that `command` starts until it ends.
fn talk(
    start: Start,
    command: &[String],
    mut typed: impl Read + Send + 'static,
    screen: impl Write,
) -> io::Result<i32> {
    // One of the user has its variables from the terminal it is started in.
    let environment = spec_of(&start.agent).map_or(&[][..], |spec| spec.environment);
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| io::Error::other(tr("no command")))?;
    let mut child = Command::new(program)
        .args(arguments)
        .envs(environment.iter().copied())
        .envs(
            start
                .opencode_config
                .iter()
                .map(|c| ("OPENCODE_CONFIG_CONTENT", c)),
        )
        // The hooks of the agent are to report nothing: this program says how the conversation goes.
        .env_remove(FILE_VARIABLE)
        .envs(std::env::var_os(FILE_VARIABLE).map(|file| (CHAT_VARIABLE, file)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), format!("{program}: {error}")))?;
    let pipes = (child.stdin.take(), child.stdout.take());
    let (Some(input), Some(output)) = pipes else {
        return Err(io::Error::other("no pipes"));
    };
    let (events, heard) = mpsc::channel();
    let from_agent = events.clone();
    thread::spawn(move || {
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            // What is no message of the protocol is passed over.
            if let Ok(message) = serde_json::from_slice(&line)
                && from_agent.send(Event::Agent(message)).is_err()
            {
                return;
            }
        }
        let _ = from_agent.send(Event::Gone);
    });
    thread::spawn(move || {
        let mut reader = Reader::default();
        let mut buffer = [0; 8 * 1024];
        loop {
            let found = match typed.read(&mut buffer) {
                Ok(0) | Err(_) => vec![Input::End],
                Ok(read) => reader.feed(&buffer[..read]),
            };
            let end = found.last() == Some(&Input::End);
            if events.send(Event::Typed(found)).is_err() || end {
                return;
            }
        }
    });
    let mut bridge = Bridge::new(start, input, screen);
    let talked = (|| {
        bridge.begin()?;
        for event in &heard {
            match event {
                Event::Typed(found) => {
                    for input in found {
                        if input == Input::End {
                            return Ok(());
                        }
                        bridge.typed(input)?;
                    }
                }
                Event::Agent(message) => bridge.heard(&message)?,
                Event::Gone => bridge.gone()?,
            }
        }
        Ok(())
    })();
    // Its input closes, at which an agent ends.
    drop(bridge);
    if talked.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    talked.map(|()| status.code().unwrap_or(1))
}

/// `orcxide acp AGENT [--full-access] [--model M] [--continue ID] [--prompt TEXT] -- PROGRAM [ARGUMENTS]`.
pub fn run(words: &[String]) -> ExitCode {
    let Some((mut start, command)) = asked(words) else {
        eprintln!("orcxide: usage: orcxide acp AGENT [OPTIONS] -- PROGRAM [ARGUMENTS]");
        return ExitCode::from(2);
    };
    let (Some(records), Ok(directory)) = (records(), std::env::current_dir()) else {
        eprintln!("orcxide: there is no place to keep the chat in");
        return ExitCode::FAILURE;
    };
    start.records = records;
    start.directory = directory;
    start.status = std::env::var_os(FILE_VARIABLE)
        .filter(|file| !file.is_empty())
        .map(|file| Path::new(&file).to_owned());
    let config = Config::load().unwrap_or_default();
    crate::i18n::set_language(config.language);
    let opencode = matches!(start.agent.as_str(), "opencode" | "opencode2");
    if let Some(program) = command.first()
        && opencode
        && !config.chat.background_compaction
    {
        let version = Command::new(program)
            .arg("--version")
            .stdin(Stdio::null())
            .output();
        let version =
            version.map_or_default(|said| String::from_utf8_lossy(&said.stdout).into_owned());
        let content = std::env::var("OPENCODE_CONFIG_CONTENT").ok();
        start.opencode_config = compaction::opencode_off(&version, content.as_deref());
    }
    let raw = Raw::new();
    let talked = talk(start, &command, io::stdin(), io::stdout());
    drop(raw);
    match talked {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            eprintln!("orcxide: {error}");
            ExitCode::FAILURE
        }
    }
}
