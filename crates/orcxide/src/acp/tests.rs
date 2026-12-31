//! Chats over the protocol, with a script in the place of the agent.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use orcxide_core::{Aside, chat_window};

use super::bridge::{Bridge, Start, choices, marker};
use super::{asked, into_chat, is_chat, resume_in, talk};
use crate::config::{AgentsConfig, Surface};
use crate::launch::Launch;
use crate::status::permission_file;

/// An agent that asks before it removes, and waits to be stopped when told to.
const AGENT: &str = r#"#!/bin/sh
say() { printf '{"jsonrpc":"2.0",%s}\n' "$1"; }
update() { say "\"method\":\"session/update\",\"params\":{\"sessionId\":\"s-1\",\"update\":$1}"; }
chunk() { update "{\"sessionUpdate\":\"$1\",\"content\":{\"type\":\"text\",\"text\":\"$2\"}}"; }
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      say "\"id\":$id,\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{\"loadSession\":true}}" ;;
    *'"method":"session/new"'*)
      say "\"id\":$id,\"result\":{\"sessionId\":\"s-1\",\"models\":{\"currentModelId\":\"m1\",\"availableModels\":[{\"modelId\":\"m1\",\"name\":\"One\"},{\"modelId\":\"m2\",\"name\":\"Two\"}]},\"modes\":{\"currentModeId\":\"ask\",\"availableModes\":[{\"id\":\"ask\",\"name\":\"Ask\"},{\"id\":\"code\",\"name\":\"Code\"}]}}"
      update '{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"web","description":"Search"}]}' ;;
    *'"method":"session/set_mode"'*)
      say "\"id\":$id,\"result\":{}" ;;
    *'"method":"session/load"'*)
      chunk user_message_chunk "rm it"
      say "\"id\":$id,\"result\":{}" ;;
    *'"method":"session/set_model"'*)
      say "\"id\":$id,\"result\":{}" ;;
    *'rm it'*)
      prompt=$id
      chunk agent_thought_chunk "Hm"
      update '{"sessionUpdate":"tool_call","toolCallId":"c1","title":"Remove","kind":"execute","rawInput":{"command":"rm a"},"status":"pending"}'
      say '"id":"ask","method":"session/request_permission","params":{"sessionId":"s-1","toolCall":{"toolCallId":"c1","kind":"execute","rawInput":{"command":"rm a"}},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"},{"optionId":"no","name":"Deny","kind":"reject_once"}]}'
      read -r answer
      case "$answer" in
        *'"optionId":"yes"'*) update '{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"removed"}}]}' ;;
        *) update '{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"failed"}' ;;
      esac
      chunk agent_message_chunk "Do"
      chunk agent_message_chunk "ne"
      say "\"id\":$prompt,\"result\":{\"stopReason\":\"end_turn\"}" ;;
    *'wait'*)
      prompt=$id
      read -r cancel
      say "\"id\":$prompt,\"result\":{\"stopReason\":\"cancelled\"}" ;;
  esac
done
"#;

struct Screen(Arc<Mutex<Vec<u8>>>);

impl Write for Screen {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Talking = (
    thread::JoinHandle<io::Result<i32>>,
    io::PipeWriter,
    Arc<Mutex<Vec<u8>>>,
);

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        Self::with(name, AGENT)
    }

    fn with(name: &str, agent: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        crate::stand_in::write(root.join("agent"), agent);
        Self(root)
    }

    fn start(&self) -> Start {
        Start {
            agent: "opencode".to_owned(),
            directory: self.0.clone(),
            records: self.0.join("chats"),
            status: Some(self.0.join("tab")),
            ..Start::default()
        }
    }

    /// The talk of `start`, what types into it, and what it printed.
    fn talk(&self, start: Start) -> Talking {
        let (input, keys) = io::pipe().expect("pipe");
        let screen = Arc::new(Mutex::new(Vec::new()));
        let shown = Screen(screen.clone());
        let command = [self.0.join("agent").to_string_lossy().into_owned()];
        let talk = thread::spawn(move || talk(start, &command, input, shown));
        (talk, keys, screen)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < end, "no {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn says(file: &Path, state: &str) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| text == state)
}

#[test]
fn a_turn_is_recorded_asks_in_the_chat_and_is_stopped_with_escape() {
    let place = Place::new("acp-turn");
    let status = place.0.join("tab");
    let (talk, mut types, screen) = place.talk(place.start());
    until("conversation", || says(&status, "done"));
    let record = place.0.join("chats/opencode/s-1.jsonl");
    let named = std::fs::read_to_string(marker(&status)).expect("marker");
    assert_eq!(Path::new(&named), record);
    let models = std::fs::read_to_string(choices(&status)).expect("models");
    assert!(models.contains(r#""model":"m1""#), "{models}");
    until("commands", || {
        crate::acp::commands(&status) == [("web".to_owned(), "Search".to_owned())]
    });
    types.write_all(b"/mode code\r").expect("typed");
    until("mode", || {
        let kept = std::fs::read_to_string(choices(&status)).unwrap_or_default();
        kept.contains(r#""current":"code""#)
    });

    types.write_all(b"rm it\r").expect("typed");
    until("question", || says(&status, "waiting"));
    let asking = std::fs::read_to_string(permission_file(&status)).expect("asked");
    assert!(asking.contains("rm a"), "{asking}");
    types.write_all(b"1").expect("typed");
    until("end of the turn", || says(&status, "done"));
    assert!(!permission_file(&status).exists());

    types.write_all(b"wait\r").expect("typed");
    until("turn", || says(&status, "working"));
    types.write_all(b"\x1b").expect("typed");
    until("stop", || says(&status, "done"));
    drop(types);
    assert_eq!(talk.join().expect("joined").expect("talked"), 0);

    let shown = chat_window("acp", &record, 50);
    let texts: Vec<&str> = shown.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["rm it", "Hm", "Bash rm a", "Done", "wait", ""]);
    let call = shown.messages[2].call.as_ref().expect("call");
    assert_eq!(call.output.as_deref(), Some("removed"));
    assert_eq!(shown.messages[5].aside, Some(Aside::Interrupted));
    let screen = String::from_utf8(screen.lock().expect("lock").clone()).expect("text");
    assert!(
        screen.contains("1: Allow") && screen.contains("Done"),
        "{screen}"
    );

    // Going on with it adds nothing of what the agent tells again.
    let before = std::fs::read_to_string(&record).expect("record");
    let start = Start {
        resume: Some("s-1".to_owned()),
        ..place.start()
    };
    std::fs::remove_file(&status).expect("removed");
    let (talk, types, _) = place.talk(start);
    until("conversation", || says(&status, "done"));
    drop(types);
    talk.join().expect("joined").expect("talked");
    assert_eq!(std::fs::read_to_string(&record).expect("record"), before);
}

#[test]
fn with_full_access_nothing_is_asked() {
    let place = Place::new("acp-full");
    let status = place.0.join("tab");
    let start = Start {
        full_access: true,
        prompt: Some("rm it".to_owned()),
        ..place.start()
    };
    let (talk, types, _) = place.talk(start);
    let record = place.0.join("chats/opencode/s-1.jsonl");
    until("end of the turn", || {
        says(&status, "done") && std::fs::read_to_string(&record).is_ok_and(|r| r.contains("Do"))
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
    assert!(!permission_file(&status).exists());
    let shown = chat_window("acp", &record, 50);
    let call = shown.messages[2].call.as_ref().expect("call");
    assert_eq!(call.output.as_deref(), Some("removed"));
}

#[test]
fn an_agent_is_held_to_its_mode_before_anything_is_sent() {
    let place = Place::new("acp-mode");
    let status = place.0.join("tab");
    let start = Start {
        mode: Some("code".to_owned()),
        prompt: Some("rm it".to_owned()),
        ..place.start()
    };
    let (talk, mut types, _) = place.talk(start);
    until("question", || says(&status, "waiting"));
    let kept = std::fs::read_to_string(choices(&status)).expect("choices");
    assert!(kept.contains(r#""current":"code""#), "{kept}");
    types.write_all(b"1").expect("typed");
    until("end of the turn", || says(&status, "done"));
    drop(types);
    talk.join().expect("joined").expect("talked");

    // Without a mode for the chosen permissions nothing is sent to it.
    let place = Place::new("acp-unheld");
    let start = Start {
        mode: Some(String::new()),
        prompt: Some("rm it".to_owned()),
        ..place.start()
    };
    let (talk, types, screen) = place.talk(start);
    let shown = || String::from_utf8_lossy(&screen.lock().expect("lock")).into_owned();
    until("refusal", || shown().contains("has no mode"));
    drop(types);
    talk.join().expect("joined").expect("talked");
    let record = std::fs::read_to_string(place.0.join("chats/opencode/s-1.jsonl"));
    assert!(!record.expect("record").contains(r#""type":"user""#));
}

#[test]
fn an_agent_with_modes_of_its_own_is_neither_flagged_nor_answered_for() {
    use orcxide_core::Permissions;
    let agent = crate::config::CustomAcpAgent {
        id: "vibe".to_owned(),
        name: "Vibe".to_owned(),
        command: vec!["vibe".to_owned()],
        full_access_args: vec!["--yes".to_owned()],
        permission_modes: Some(crate::config::PermissionModes {
            ask: "default".to_owned(),
            full_access: Some("bypass".to_owned()),
            ..crate::config::PermissionModes::default()
        }),
        ..crate::config::CustomAcpAgent::default()
    };
    let words = |permissions| {
        let agents = AgentsConfig {
            permissions,
            acp: vec![agent.clone()],
            ..AgentsConfig::default()
        };
        let mut launch = Launch {
            directory: None,
            id: Some("vibe"),
            key: Some("vibe".to_owned()),
            name: "Vibe".to_owned(),
            program: "/bin/vibe".into(),
            arguments: vec!["acp".to_owned()],
            head: 0,
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        };
        into_chat(&mut launch, &agents, "orcxide");
        launch.arguments.join(" ")
    };
    for (permissions, told) in [
        (
            Permissions::FullAccess,
            "acp vibe --mode bypass -- /bin/vibe acp",
        ),
        (Permissions::Ask, "acp vibe --mode default -- /bin/vibe acp"),
        (
            Permissions::Auto,
            "acp vibe --mode-missing -- /bin/vibe acp",
        ),
        (Permissions::Own, "acp vibe -- /bin/vibe acp"),
    ] {
        assert_eq!(words(permissions), told);
    }
}

#[test]
fn an_agent_opens_as_a_chat_when_new_ones_do_and_it_can() {
    let launch = |id: &'static str, arguments: &[&str]| Launch {
        directory: None,
        id: Some(id),
        key: Some(id.to_owned()),
        name: id.to_owned(),
        program: "/bin/agent".into(),
        arguments: arguments.iter().map(|a| (*a).to_owned()).collect(),
        head: 0,
        environment: Vec::new(),
        mcp_servers: Vec::new(),
        prompt: Some("mend it".to_owned()),
        host: None,
        custom: None,
    };
    let mut agents = AgentsConfig::default();
    let mut grok = launch("grok", &["--always-approve"]);
    let terminal = grok.clone();
    into_chat(&mut grok, &agents, "/bin/orcxide");
    assert_eq!(grok, terminal);

    // A choice of its own counts over the default, either way.
    let own = |surface| {
        let mut agents = AgentsConfig::default();
        let settings = agents.settings.entry("grok".to_owned()).or_default();
        settings.surface = Some(surface);
        agents
    };
    let mut chosen = terminal.clone();
    into_chat(&mut chosen, &own(Surface::Chat), "/bin/orcxide");
    assert!(is_chat(&chosen));
    let mut kept = terminal.clone();
    let mut chats = own(Surface::Terminal);
    chats.default_surface = Surface::Chat;
    assert_eq!(chats.surface_of("grok:work"), Surface::Terminal);
    into_chat(&mut kept, &chats, "/bin/orcxide");
    assert_eq!(kept, terminal);

    agents.default_surface = Surface::Chat;
    into_chat(&mut grok, &agents, "/bin/orcxide");
    assert!(is_chat(&grok));
    assert_eq!(grok.program, Path::new("/bin/orcxide"));
    assert_eq!(
        grok.arguments,
        [
            "acp",
            "grok",
            "--full-access",
            "--prompt",
            "mend it",
            "--",
            "/bin/agent",
            "agent",
            "--always-approve",
            "stdio",
        ]
    );
    assert_eq!(grok.prompt, None);
    // The program takes this as a command of its own.
    let here = Path::new("/");
    assert!(crate::cli::refusal(&grok.arguments, here, "".as_ref()).is_none());
    resume_in(&mut grok, &agents, "/bin/orcxide", "grok", "s-1");
    let (start, command) = asked(&grok.arguments[1..]).expect("read");
    assert_eq!(start.resume.as_deref(), Some("s-1"));
    assert_eq!(start.prompt.as_deref(), Some("mend it"));
    assert_eq!(command[0], "/bin/agent");

    // Claude Code is driven over its own protocol.
    let mut claude = launch("claude", &[]);
    into_chat(&mut claude, &agents, "/bin/orcxide");
    assert!(crate::structured::is_chat(&claude) && !is_chat(&claude));
}

#[test]
fn after_the_agent_ended_what_is_typed_stays_in_the_chat() {
    let place = Place::new("acp-ended");
    crate::stand_in::write(
        place.0.join("agent"),
        &AGENT.replace("    *'wait'*)", "    *'leave'*) exit 3 ;;\n    *'wait'*)"),
    );
    let status = place.0.join("tab");
    let (talk, mut types, screen) = place.talk(place.start());
    until("conversation", || says(&status, "done"));
    types.write_all(b"leave\r").expect("typed");
    let shown = || String::from_utf8_lossy(&screen.lock().expect("lock")).into_owned();
    until("end", || shown().contains("The agent ended."));
    types.write_all(b"rm -rf\r").expect("typed");
    until("answer", || {
        shown().matches("The agent ended.").count() == 2
    });
    assert!(!talk.is_finished());
    drop(types);
    assert_eq!(talk.join().expect("joined").expect("talked"), 3);
    assert!(says(&status, "done"));
}

#[test]
fn the_subagents_of_a_chat_show_while_they_run() {
    let place = Place::new("acp-subagents");
    let status = place.0.join("tab");
    let mut bridge = Bridge::new(place.start(), Vec::new(), Vec::new());
    let child = |state: &str| {
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "_opencode/session/child_update",
            "params": {"type": "status", "childSessionId": "c", "status": state, "title": "Look"},
        })
    };
    bridge.heard(&child("running")).expect("heard");
    let running = crate::subagents::running(&status);
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].label, "Look");
    bridge.heard(&child("completed")).expect("heard");
    assert_eq!(crate::subagents::running(&status).len(), 0);
}

/// An agent that takes `_session/steering` and answers it as the words say.
const STEERS: &str = r#"#!/bin/sh
here=$(dirname "$0")
say() { printf '{"jsonrpc":"2.0",%s}\n' "$1"; }
while read -r line; do
  printf '%s\n' "$line" >> "$here/told"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      say "\"id\":$id,\"result\":{\"protocolVersion\":1,\"_meta\":{\"steering\":{\"supported\":true}}}" ;;
    *'"method":"session/new"'*)
      say "\"id\":$id,\"result\":{\"sessionId\":\"s-1\"}" ;;
    *'"method":"_session/steering"'*'and this'*)
      say "\"id\":$id,\"result\":{\"outcome\":\"injected\"}" ;;
    *'"method":"_session/steering"'*)
      say "\"id\":$id,\"result\":{\"outcome\":\"failed\"}" ;;
    *'"method":"session/cancel"'*)
      say "\"id\":$prompt,\"result\":{\"stopReason\":\"cancelled\"}" ;;
    *'"method":"session/prompt"'*'instead'*)
      say "\"id\":$id,\"result\":{\"stopReason\":\"end_turn\"}" ;;
    *'"method":"session/prompt"'*)
      prompt=$id ;;
  esac
done
"#;

#[test]
fn words_sent_during_a_turn_steer_it_or_end_it() {
    let place = Place::with("acp-steer", STEERS);
    let start = Start {
        agent: "copilot".to_owned(),
        ..place.start()
    };
    let (talk, mut types, _) = place.talk(start);
    let told = || std::fs::read_to_string(place.0.join("told")).unwrap_or_default();
    let record = || {
        let kept = place.0.join("chats/copilot/s-1.jsonl");
        std::fs::read_to_string(kept).unwrap_or_default()
    };
    types.write_all(b"work\r").expect("typed");
    until("prompt", || told().contains("session/prompt"));
    types.write_all(b"and this\r").expect("typed");
    until("steered", || record().contains(r#""text":"and this""#));
    assert!(!told().contains("session/cancel"));
    // What is refused cancels the turn and goes as the next one, without saying that the user stopped it.
    types.write_all(b"do that instead\r").expect("typed");
    until("sent anew", || {
        record().contains(r#""text":"do that instead""#)
    });
    assert!(told().contains("session/cancel"));
    assert!(!record().contains("interrupted"));
    drop(types);
    talk.join().expect("joined").expect("talked");
}
