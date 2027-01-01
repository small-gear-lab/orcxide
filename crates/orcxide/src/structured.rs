// When an agent opens as a structured chat follows Orca (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/main/claude/structured/launch/claude-structured-launch-args.ts
//   src/main/claude/structured/permissions/claude-full-access-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The structured chats of Claude Code and Codex: `orcxide structured AGENT` drives one in a terminal of the daemon, so that it
//! lives on when the window closes, and speaks the protocol that the agent has for programs. The chat view shows the
//! conversation that the agent writes down, with what [`Live`] adds to it.

mod claude;
mod codex;
pub mod compaction;
pub mod context;
pub mod environment;
pub mod form;
pub mod goal;
mod live;
pub mod mcp;
mod session;
mod skills;
#[cfg(test)]
mod tests;
pub mod workflow;

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

pub use live::{Activity, Live, Retry, Trouble, Ultracode, file as live_file, marker};
pub use session::CUT_OFF;
pub use session::{Answered, Order, Room, Turn};

use crate::acp::Raw;
use crate::config::{AgentsConfig, ChatConfig, Config, Surface};
use crate::i18n::tr;
use crate::launch::Launch;
use crate::status::FILE_VARIABLE;
use claude::Claude;
use session::{Start, record_of, talk};

/// The subcommand of the program that drives a chat.
pub const COMMAND: &str = "structured";
/// What stands before the command of the agent. Not `--`, which ends the options of the agent itself.
const RUN: &str = "--run";

/// The agents that are driven so.
fn is_driven(agent: &str) -> bool {
    matches!(agent, "claude" | "codex")
}

/// Whether `launch` is a structured chat.
pub fn is_chat(launch: &Launch) -> bool {
    launch.arguments.first().is_some_and(|a| a == COMMAND)
        && launch.arguments.get(1).map(String::as_str) == launch.id
}

/// Make `launch` one of `orcxide`, which drives what it would have started.
fn drive(launch: &mut Launch, orcxide: &str) {
    let Some(id) = launch.id else {
        return;
    };
    let mut arguments = vec![COMMAND.to_owned(), id.to_owned()];
    if let Some(prompt) = launch.prompt.take() {
        arguments.extend(["--prompt".to_owned(), prompt]);
    }
    arguments.push(RUN.to_owned());
    arguments.push(launch.program.to_string_lossy().into_owned());
    arguments.append(&mut launch.arguments);
    launch.arguments = arguments;
    launch.head = launch.arguments.len();
    launch.program = PathBuf::from(orcxide);
}

/// Make the launch of a new agent into that of its structured chat, when new agents open as chats and the agent is
/// driven that way. As Orca: not on an SSH host.
pub fn into_chat(launch: &mut Launch, agents: &AgentsConfig, orcxide: &str) {
    let chosen = launch
        .id
        .is_some_and(|id| is_driven(id) && agents.surface_of(id) == Surface::Chat);
    if !chosen || launch.host.is_some() || is_chat(launch) {
        return;
    }
    drive(launch, orcxide);
}

/// Whether a chat of `launch` that a bot starts is a structured one.
pub fn drives(launch: &Launch) -> bool {
    is_chat(launch) || launch.id.is_some_and(is_driven) && launch.host.is_none()
}

/// Make the launch of a chat of a bot into that of its structured chat. In Orca the chats of bots are its native
/// ones, whatever new agents open as.
pub fn into_bot_chat(launch: &mut Launch, orcxide: &str) {
    if drives(launch) && !is_chat(launch) {
        drive(launch, orcxide);
    }
}

/// Give a launch of a structured chat its first message, which may be chosen after it was made one.
pub fn add_prompt(arguments: &mut Vec<String>, prompt: &str) {
    let at = arguments.iter().position(|a| a == RUN).unwrap_or(0);
    arguments.splice(at..at, ["--prompt".to_owned(), prompt.to_owned()]);
}

/// Have a structured chat that starts take the turn of a group chat first.
pub fn add_turn(arguments: &mut Vec<String>, turn: &Turn) {
    let at = arguments.iter().position(|a| a == RUN).unwrap_or(0);
    let turn = serde_json::to_string(turn).unwrap_or_default();
    arguments.splice(at..at, ["--turn".to_owned(), turn]);
}

/// Where it is kept which conversations are structured chats.
fn records() -> Option<PathBuf> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let state = variable("XDG_STATE_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".local/state")))?;
    Some(state.join("orcxide/structured"))
}

/// Have `launch` go on with the conversation `session` as a structured chat, when it was one, as in Orca, where a
/// conversation keeps its form. False when it was none.
pub fn resume_in(launch: &mut Launch, orcxide: &str, agent: &str, session: &str) -> bool {
    let kind = agent.split(':').next().unwrap_or(agent);
    let recorded = records().is_some_and(|records| record_of(&records, kind, session).is_file());
    if !recorded || launch.id != Some(kind) || launch.host.is_some() || is_chat(launch) {
        return false;
    }
    drive(launch, orcxide);
    launch
        .arguments
        .splice(2..2, ["--resume".to_owned(), session.to_owned()]);
    launch.head += 2;
    true
}

/// Have `launch` of Claude Code or Codex start a structured chat on the conversation `thread`; of Codex, on a fork
/// of it up to the end of its turn `turn` when one is given. False when it can not be one.
pub fn go_on_in(launch: &mut Launch, orcxide: &str, thread: &str, turn: Option<&str>) -> bool {
    let driven = launch.id.is_some_and(is_driven);
    if !driven || launch.host.is_some() || is_chat(launch) {
        return false;
    }
    drive(launch, orcxide);
    let mut options = vec!["--resume".to_owned(), thread.to_owned()];
    if let Some(turn) = turn {
        options.extend(["--fork".to_owned(), turn.to_owned()]);
    }
    launch.head += options.len();
    launch.arguments.splice(2..2, options);
    true
}

/// Have the conversation `session`, a copy of the one of the tab that reports in `from`, go on as a structured chat
/// that is set as that one is. Nothing when the tab holds no such chat.
pub fn carry_over(agent: &str, from: &Path, session: &str) -> io::Result<()> {
    let kind = agent.split(':').next().unwrap_or(agent);
    let Some(records) = records().filter(|_| marker(from).exists()) else {
        return Ok(());
    };
    let live = Live::read(from).unwrap_or_default();
    let saved = session::Saved {
        model: live.model,
        effort: live.effort,
        mode: live.mode,
        earlier: live.earlier,
        ..session::Saved::default()
    };
    session::keep_record(&records, kind, session, &saved)
}

/// What `orcxide structured` was asked for: how to start, and the command of the agent.
fn asked(words: &[String]) -> Option<(Start, Vec<String>)> {
    let end = words.iter().position(|word| word == RUN)?;
    let (options, command) = (&words[..end], &words[end + 1..]);
    let mut options = options.iter();
    let mut start = Start {
        agent: options.next()?.clone(),
        ..Start::default()
    };
    while let Some(option) = options.next() {
        match option.as_str() {
            "--resume" => start.resume = Some(options.next()?.clone()),
            "--fork" => start.fork = Some(options.next()?.clone()),
            "--prompt" => start.prompt = Some(options.next()?.clone()),
            "--turn" => {
                let turn: Turn = serde_json::from_str(options.next()?).ok()?;
                start.prompt = Some(std::fs::read_to_string(&turn.file).ok()?);
                start.turn = Some(turn);
            }
            _ => return None,
        }
    }
    (is_driven(&start.agent) && !command.is_empty()).then(|| (start, command.to_vec()))
}

/// A new id of a conversation.
fn new_id() -> io::Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/random/uuid")?
        .trim()
        .to_owned())
}

/// Drive the agent of `command` until the chat is closed.
/// Whether the arguments of an agent name the model or the effort that it runs with.
fn names_model(arguments: &[String]) -> bool {
    arguments.iter().any(|argument| {
        let flags = ["--model", "-m", "--effort"];
        flags.contains(&argument.split('=').next().unwrap_or_default())
            || argument.starts_with("model=")
            || argument.starts_with("model_reasoning_effort=")
    })
}

fn drive_agent(
    mut start: Start,
    command: &[String],
    typed: impl io::Read + Send + 'static,
    screen: Box<dyn io::Write>,
) -> io::Result<i32> {
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| io::Error::other(tr("no command")))?;
    start.own_model = names_model(arguments);
    // Each is for the first process alone.
    let (mut prompt, mut fork) = (start.prompt.take(), start.fork.take());
    let environment = std::mem::take(&mut start.environment);
    let background_compaction = start.background_compaction;
    if start.agent == "codex" {
        let mut kept = codex::arguments(arguments);
        let flags = codex::mode_of(arguments);
        // The preamble of a bot goes over the protocol, as Orca gives it through the session.
        let preamble = preamble_of(&start);
        if preamble.is_some() {
            codex::without_preamble_setting(&mut kept, orcxide_core::BOT_PREAMBLE);
        }
        let launch = move |resume| {
            let mut protocol = codex::Codex::new(resume, flags, prompt.take());
            protocol.instructions.clone_from(&preamble);
            protocol.background_compaction = background_compaction;
            protocol.fork = fork.take();
            let mut agent = Command::new(program);
            agent.args(&kept).envs(environment.iter().cloned());
            Ok((agent, protocol))
        };
        return talk(start, launch, typed, screen);
    }
    // Full access, as its own flags ask for it.
    let full_access = arguments.iter().enumerate().any(|(at, argument)| {
        argument == "--dangerously-skip-permissions"
            || argument == "--permission-mode=bypassPermissions"
            || argument == "--permission-mode"
                && arguments
                    .get(at + 1)
                    .is_some_and(|m| m == "bypassPermissions")
    });
    // Asked once; a CLI that answers nothing is taken not to know the flag.
    let version = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    let version = version.map_or_default(|said| String::from_utf8_lossy(&said.stdout).into_owned());
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".claude")));
    // Settings of the launch's own are left alone.
    let compaction = (!arguments.iter().any(|a| a.starts_with("--settings")))
        .then(|| {
            let claude_dir = claude_dir.as_deref();
            compaction::claude(background_compaction, claude_dir, &start.directory)
        })
        .flatten();
    let thinks = claude::takes_thinking_display(&version);
    let keeps_level = claude::keeps_level_under_ultracode(&version);
    // Chats get the Artifact tools of Claude Code unless told otherwise, so off is said too. What the user set for the
    // agent itself is left, as in Orca (`claude-artifact-env.ts`).
    let artifacts = std::env::var_os(claude::ARTIFACT)
        .is_none()
        .then_some(if start.artifacts { "1" } else { "0" });
    let launch = move |resume: Option<String>| {
        let mut agent = Command::new(program);
        agent.args(arguments).envs(environment.iter().cloned());
        agent.args(claude::FLAGS);
        if let Some(settings) = &compaction {
            agent.args(["--settings", settings]);
        }
        if thinks {
            agent.args(claude::THINKING_DISPLAY);
        }
        agent.env(claude::STATE_EVENTS.0, claude::STATE_EVENTS.1);
        if let Some(artifacts) = artifacts {
            agent.env(claude::ARTIFACT, artifacts);
        }
        let session = if let Some(id) = resume {
            agent.args(["--resume", &id]);
            id
        } else {
            let id = new_id()?;
            agent.args(["--session-id", &id]);
            id
        };
        let mut protocol = Claude::new(session, full_access, prompt.take());
        protocol.keeps_level = keeps_level;
        protocol.skills.place = skills_place(&agent);
        Ok((agent, protocol))
    };
    talk(start, launch, typed, screen)
}

/// Where to look for the skills of the MCP servers of Claude Code as `agent` runs it.
fn skills_place(agent: &Command) -> skills::Place {
    let set = |name: &str| {
        let set = agent.get_envs().find(|(key, _)| *key == name);
        match set {
            Some((_, value)) => value.map(std::ffi::OsStr::to_owned),
            None => std::env::var_os(name),
        }
    };
    let config = set("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set("HOME")?).join(".claude")));
    skills::Place {
        program: agent.get_program().into(),
        config,
        curl: vec!["curl".to_owned()],
    }
}

/// What the bot that the agent is, is told at its start.
fn preamble_of(start: &Start) -> Option<String> {
    let bot = start.bots.as_ref()?.get(start.bot.as_deref()?).ok()?;
    std::fs::read_to_string(bot.home.join(orcxide_core::BOT_PREAMBLE)).ok()
}

/// The variables of the login shell that the agent of a chat gets, as the settings say.
fn from_the_shell(chat: &ChatConfig) -> Vec<(OsString, OsString)> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    let Some(shell) = environment::of_login_shell(&shell) else {
        return Vec::new();
    };
    let own = std::env::vars_os().collect();
    let (all, names) = (chat.share_shell_variables, &chat.shell_variables);
    environment::to_set(&shell, &own, all, names)
        .into_iter()
        .collect()
}

/// `orcxide structured AGENT [--resume ID] [--prompt TEXT] --run PROGRAM [ARGUMENTS]`.
pub fn run(words: &[String]) -> ExitCode {
    let Some((mut start, command)) = asked(words) else {
        eprintln!("orcxide: usage: orcxide structured AGENT [OPTIONS] --run PROGRAM [ARGUMENTS]");
        return ExitCode::from(2);
    };
    let (Some(records), Ok(directory)) = (records(), std::env::current_dir()) else {
        eprintln!("orcxide: there is no place to keep the chat in");
        return ExitCode::FAILURE;
    };
    start.records = records;
    start.directory = directory;
    start.bots = crate::launch::bots_of_user();
    start.bot = std::env::var(crate::launch::BOT_VARIABLE)
        .ok()
        .filter(|folder| !folder.is_empty());
    start.status = std::env::var_os(FILE_VARIABLE)
        .filter(|file| !file.is_empty())
        .map(|file| Path::new(&file).to_owned());
    let config = Config::load().ok();
    if let Some(config) = &config {
        crate::i18n::set_language(config.language);
        start.artifacts = config.chat.claude_artifacts;
    }
    let chat = config.unwrap_or_default().chat;
    start.environment = from_the_shell(&chat);
    start.background_compaction = chat.background_compaction;
    let raw = Raw::new();
    let driven = drive_agent(start, &command, io::stdin(), Box::new(io::stdout()));
    drop(raw);
    match driven {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            eprintln!("orcxide: {error}");
            ExitCode::FAILURE
        }
    }
}
