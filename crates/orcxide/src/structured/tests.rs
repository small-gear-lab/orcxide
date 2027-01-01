//! Structured chats, with a script in the place of the agent.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::session::{Core, Start};
use super::{Live, Order, Room, Turn, Ultracode, add_prompt, drive_agent, into_chat, is_chat, mcp};
use crate::acp::input::told;
use crate::config::{AgentsConfig, Surface};
use crate::launch::Launch;
use crate::status::{permission_file, question_file, session_file};

/// Claude Code as far as the client talks to it. It keeps what it was started with and what it was told.
const CLAUDE: &str = r#"#!/bin/sh
here=$(dirname "$0")
[ "$1" = --version ] && { cat "$here/version" 2>/dev/null || echo '2.1.94 (Claude Code)'; exit 0; }
printf '%s\n' "$@" > "$here/started-with"
printf '%s\n' "${ORCXIDE_CHAT-none}" > "$here/chat"
printf '%s\n' "${CLAUDE_CODE_ARTIFACT-unset}" > "$here/artifact"
say() { printf '%s\n' "$1"; }
state() { say "{\"type\":\"system\",\"subtype\":\"session_state_changed\",\"state\":\"$1\"}"; }
event() { say "{\"type\":\"stream_event\",\"parent_tool_use_id\":null,\"event\":$1}"; }
words() {
  event '{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}'
  event "{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"$1\"}}"
}
result() { say "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"$1\"}"; }
while read -r line; do
  printf '%s\n' "$line" >> "$here/told"
  case "$line" in
    *'shared group'*)
      state running
      say '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"Let me see."}]}}'
      say '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"text","text":"Looked."}]}}'
      result Looked.
      state idle ;;
    *'"subtype":"initialize"'*)
      say '{"type":"control_response","response":{"subtype":"success","request_id":"orcxide-1","response":{"models":[{"value":"opus","displayName":"Opus","supportedEffortLevels":["high","xhigh"]}],"commands":[{"name":"mcp__a__b","description":"B"}]}}}' ;;
    *'rm it'*)
      state running
      event '{"type":"message_start","message":{"id":"m1"}}'
      event '{"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}'
      event '{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Hm"}}'
      say '{"type":"control_request","request_id":"ask","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm a"},"tool_use_id":"t1","permission_suggestions":[{"type":"addRules","destination":"localSettings"}]}}'
      state requires_action
      read -r answer
      printf '%s\n' "$answer" >> "$here/told"
      say '{"type":"system","subtype":"api_retry","attempt":1,"max_retries":9,"retry_delay_ms":5,"error_status":529,"error":"overloaded"}'
      read -r go < "$here/go"
      words Done
      result Done
      state idle ;;
    *'which one'*)
      state running
      say '{"type":"control_request","request_id":"q","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Which?","header":"Pick","options":[{"label":"A"},{"label":"B"}]}]},"tool_use_id":"t2"}}'
      read -r answer
      printf '%s\n' "$answer" >> "$here/told"
      result ok
      state idle ;;
    *'wait'*)
      state running ;;
    *'"subtype":"interrupt"'*)
      say '{"type":"result","subtype":"error_during_execution","is_error":true,"result":""}'
      state idle ;;
    *'"subtype":"set_permission_mode"'*|*'"subtype":"set_model"'*|*'"subtype":"apply_flag_settings"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      case "$line" in
        *'"model":"nope"'*|*'"mode":"bypassPermissions"'*)
          say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\"request_id\":\"$id\",\"error\":\"No such model\"}}" ;;
        *) say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{}}}" ;;
      esac ;;
    *'/goal ship it'*)
      state running
      say '{"type":"assistant","parent_tool_use_id":null,"message":{"model":"<synthetic>","content":[{"type":"text","text":"Goal set: ship it"}]}}'
      say '{"type":"assistant","parent_tool_use_id":null,"message":{"model":"opus","content":[{"type":"text","text":"On it."}]}}'
      say '{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":"Stop hook feedback:\n[ship it]: not yet"}}'
      result ok
      state idle ;;
    *'/goal clear'*)
      say '{"type":"assistant","parent_tool_use_id":null,"message":{"model":"<synthetic>","content":[{"type":"text","text":"Goal cleared: ship it"}]}}'
      result ''
      state idle ;;
    *'fan out'*)
      state running
      say '{"type":"system","subtype":"task_started","task_id":"w1","task_type":"local_workflow","description":"Review"}'
      say '{"type":"system","subtype":"task_progress","task_id":"w1","workflow_progress":[{"type":"workflow_phase","index":1,"title":"Find"},{"type":"workflow_agent","index":0,"label":"read","phaseIndex":1,"state":"progress"}]}'
      say '{"type":"system","subtype":"task_notification","task_id":"w1","status":"completed"}'
      result ok
      state idle ;;
    *'make a plan'*)
      state running
      say '{"type":"control_request","request_id":"p","request":{"subtype":"can_use_tool","tool_name":"ExitPlanMode","input":{"plan":"1. Mend"},"tool_use_id":"t3"}}'
      read -r answer
      printf '%s\n' "$answer" >> "$here/told"
      result ok
      state idle ;;
    *'sign up'*)
      state running
      say '{"type":"control_request","request_id":"f","request":{"subtype":"elicitation","mcp_server_name":"docs","mode":"form","message":"Who?","requested_schema":{"type":"object","required":["name"],"properties":{"name":{"type":"string"},"age":{"type":"integer"}}}}}'
      read -r answer
      printf '%s\n' "$answer" >> "$here/told"
      result ok
      state idle ;;
    *'"subtype":"mcp_status"'*)
      docs=needs-auth
      [ -f "$here/signed" ] && docs=connected
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{\"mcpServers\":[{\"name\":\"files\",\"status\":\"connected\"},{\"name\":\"docs\",\"status\":\"$docs\",\"config\":{\"type\":\"http\"}}]}}}" ;;
    *'"subtype":"mcp_authenticate"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{\"authUrl\":\"https://example.com/sign\",\"callbackExpected\":true}}}" ;;
    *'"subtype":"mcp_toggle"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"error\",\"request_id\":\"$id\",\"error\":\"Not allowed\"}}" ;;
    *'"subtype":"get_context_usage"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      say "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{\"totalTokens\":40,\"maxTokens\":200,\"categories\":[{\"name\":\"Messages\",\"tokens\":12}]}}}" ;;
    *'spawn two'*)
      state running
      say '{"type":"system","subtype":"task_started","task_id":"a1","tool_use_id":"t1","task_type":"local_agent"}'
      say '{"type":"system","subtype":"task_started","task_id":"b1","tool_use_id":"t2","task_type":"local_bash"}'
      say '{"type":"system","subtype":"task_started","task_id":"a2","tool_use_id":"t3","task_type":"local_agent"}'
      say '{"type":"system","subtype":"task_notification","task_id":"a1","status":"completed"}'
      result ok
      state idle ;;
    *'who am i'*)
      say '{"type":"assistant","parent_tool_use_id":null,"error":"authentication_failed","message":{"content":[{"type":"text","text":"Not logged in · Please run /login"}]}}'
      say '{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}'
      state idle ;;
    *'fail'*)
      say '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"It broke"}' ;;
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
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        crate::stand_in::write(root.join("claude"), CLAUDE);
        let made = std::process::Command::new("mkfifo")
            .arg(root.join("go"))
            .status();
        assert!(made.expect("mkfifo").success());
        Self(root)
    }

    fn start(&self) -> Start {
        Start {
            agent: "claude".to_owned(),
            directory: self.0.clone(),
            records: self.0.join("structured"),
            status: Some(self.status()),
            ..Start::default()
        }
    }

    fn status(&self) -> PathBuf {
        self.0.join("tab")
    }

    /// The talk of `start`, what types into it, and what it printed.
    fn talk(&self, start: Start, arguments: &[&str]) -> Talking {
        let (input, keys) = io::pipe().expect("pipe");
        let screen = Arc::new(Mutex::new(Vec::new()));
        let shown = Box::new(Screen(screen.clone()));
        let mut command = vec![self.0.join("claude").to_string_lossy().into_owned()];
        command.extend(arguments.iter().map(|a| (*a).to_owned()));
        let talk = thread::spawn(move || drive_agent(start, &command, input, shown));
        (talk, keys, screen)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    fn live(&self) -> Live {
        Live::read(&self.status()).unwrap_or_default()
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
fn a_turn_streams_asks_in_the_chat_and_retries() {
    let place = Place::new("structured-turn");
    let status = place.status();
    let (talk, mut types, _) = place.talk(place.start(), &["--model", "opus"]);
    until("start", || place.read("told").contains("initialize"));
    let started = place.read("started-with");
    let words: Vec<&str> = started.lines().collect();
    assert!(
        words
            .windows(2)
            .any(|w| w == ["--thinking-display", "summarized"]),
        "{words:?}"
    );
    assert_eq!(words[..3], ["--model", "opus", "-p"]);
    assert_eq!(words[words.len() - 2], "--session-id");
    let session = words[words.len() - 1].to_owned();
    // What the agent runs can still tell which chat it is run from.
    assert_eq!(place.read("chat").trim(), status.to_string_lossy());
    // Nothing is kept of a conversation in which nothing was said.
    assert!(!session_file(&status).exists());

    types.write_all(b"rm it\r").expect("typed");
    until("request", || says(&status, "waiting"));
    assert_eq!(place.read("tab.session"), session);
    let record = place.0.join(format!("structured/claude/{session}.json"));
    assert!(record.is_file());
    until("thought", || {
        place
            .live()
            .blocks
            .first()
            .is_some_and(|b| b.thought && b.text == "Hm")
    });
    let asking = std::fs::read_to_string(permission_file(&status)).expect("asked");
    assert!(asking.contains("rm a") && asking.contains(r#""always":true"#));

    types.write_all(b"2").expect("typed");
    until("retry", || {
        let live = place.live();
        !live.retries.is_empty() && matches!(live.activity, Some(super::Activity::Retrying(_)))
    });
    let retry = place.live().retries[0].clone();
    assert!(
        retry.contains("1 of 9") && retry.contains("529 overloaded"),
        "{retry}"
    );
    let told = place.read("told");
    let answer = told.lines().last().expect("answer");
    assert!(answer.contains(r#""behavior":"allow""#), "{answer}");
    assert!(answer.contains(r#""destination":"session""#), "{answer}");
    assert!(!permission_file(&status).exists());

    let Some(super::Activity::Retrying(retried)) = place.live().activity else {
        panic!("{:?}", place.live().activity);
    };
    assert_eq!(retried.kind, super::Trouble::ServerBusy);
    assert_eq!((retried.attempt, retried.most), (Some(1), Some(9)));
    assert!(retried.at_ms.is_some());
    std::fs::write(place.0.join("go"), "go\n").expect("go");
    until("end of the turn", || says(&status, "done"));
    drop(types);
    assert_eq!(talk.join().expect("joined").expect("talked"), 0);
    let live = place.live();
    assert_eq!(live.blocks.last().expect("words").text, "Done");
    assert_eq!(live.retries.len(), 1, "the row stays for the turn");
}

#[test]
fn a_question_is_answered_a_turn_is_stopped_and_a_failure_is_said() {
    let place = Place::new("structured-question");
    let status = place.status();
    let (talk, mut types, screen) = place.talk(place.start(), &[]);
    types.write_all(b"which one\r").expect("typed");
    until("question", || says(&status, "waiting"));
    assert!(
        std::fs::read_to_string(question_file(&status))
            .expect("asked")
            .contains("Which?")
    );
    // A digit is no answer to a question.
    types.write_all(b"1").expect("typed");
    types
        .write_all(&told(r#"[{"chosen":[1],"other":""}]"#))
        .expect("answered");
    until("end of the turn", || says(&status, "done"));
    assert!(!question_file(&status).exists());
    let told = place.read("told");
    assert!(told.contains(r#""answers":{"Which?":"B"}"#), "{told}");

    types.write_all(b"wait\r").expect("typed");
    until("turn", || says(&status, "working"));
    types.write_all(b"\x1b").expect("typed");
    until("stop", || says(&status, "done"));
    assert!(place.read("told").contains(r#""cancel_queued":true"#));
    let live = place.live();
    assert!(live.interrupted && live.errors.is_empty(), "{live:?}");

    types.write_all(b"fail\r").expect("typed");
    until("failure", || place.live().errors == ["It broke"]);
    assert!(!place.live().interrupted);
    drop(types);
    talk.join().expect("joined").expect("talked");
    let screen = String::from_utf8(screen.lock().expect("lock").clone()).expect("text");
    assert!(screen.contains("It broke"), "{screen}");
}

#[test]
fn full_access_allows_all_but_what_needs_a_person() {
    let place = Place::new("structured-full");
    let status = place.status();
    let start = Start {
        prompt: Some("rm it".to_owned()),
        ..place.start()
    };
    let (talk, mut types, _) = place.talk(start, &["--dangerously-skip-permissions"]);
    until("retry", || {
        let live = place.live();
        !live.retries.is_empty() && matches!(live.activity, Some(super::Activity::Retrying(_)))
    });
    assert!(!permission_file(&status).exists());
    std::fs::write(place.0.join("go"), "go\n").expect("go");
    until("end of the turn", || says(&status, "done"));
    types.write_all(b"which one\r").expect("typed");
    until("question", || says(&status, "waiting"));
    // Escape stops the turn that asks.
    types.write_all(b"\x1b").expect("typed");
    until("interrupt", || place.read("told").contains("interrupt"));
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_conversation_that_is_gone_on_with_is_found_at_once() {
    let place = Place::new("structured-resume");
    let status = place.status();
    let start = Start {
        resume: Some("s-7".to_owned()),
        ..place.start()
    };
    let (talk, types, _) = place.talk(start, &[]);
    until("start", || says(&status, "done"));
    assert_eq!(place.read("tab.session"), "s-7");
    until("agent", || {
        place.read("started-with").contains("--resume\ns-7")
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_new_chat_begins_with_the_model_and_effort_chosen_last() {
    let place = Place::new("structured-picks");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    types
        .write_all(b"/model opus\r/effort high\r/model nope\r")
        .expect("typed");
    until("choices", || {
        place.read("told").contains("nope") && place.live().effort.as_deref() == Some("high")
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
    std::fs::remove_file(place.0.join("told")).expect("removed");

    let (talk, types, _) = place.talk(place.start(), &[]);
    until("set", || place.live().effort.as_deref() == Some("high"));
    assert_eq!(place.live().model.as_deref(), Some("opus"));
    drop(types);
    talk.join().expect("joined").expect("talked");
    std::fs::remove_file(place.0.join("told")).expect("removed");

    // A launch that names a model keeps it.
    let (talk, mut types, _) = place.talk(place.start(), &["--model", "haiku"]);
    types.write_all(b"wait\r").expect("typed");
    until("sent", || place.read("told").contains("wait"));
    assert!(!place.read("told").contains("set_model"));
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_model_without_the_chosen_effort_runs_its_own_default_or_none() {
    let place = Place::new("structured-effort-carried");
    let model = |id: &str, efforts: &[&str], default: Option<&str>| super::live::Model {
        id: id.to_owned(),
        efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
        default_effort: default.map(str::to_owned),
        ..Default::default()
    };
    let screen = || Box::new(Vec::new());
    let mut core = super::session::Core::new(place.start(), screen(), screen());
    core.change(true, |live| {
        live.models = vec![
            model("big", &["low", "max"], None),
            model("small", &["low", "high"], Some("high")),
            model("plain", &["low"], None),
            model("quiet", &[], None),
        ];
    });
    let mut run = |id, effort: Option<&str>| {
        core.run_model("big");
        core.set(|saved| saved.effort = Some("max".to_owned()));
        core.run_model(id);
        assert_eq!(core.saved.effort.as_deref(), effort, "{id}");
    };
    run("small", Some("high"));
    run("plain", None);
    run("quiet", Some("max"));
    run("big", Some("max"));
}

#[test]
fn what_claude_lists_is_kept_and_ultracode_is_turned_on_and_off() {
    let place = Place::new("structured-listed");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("listed", || !place.live().models.is_empty());
    let live = place.live();
    assert_eq!(live.models[0].efforts, ["high", "xhigh", "ultracode"]);
    assert_eq!(live.commands, [("mcp__a__b".to_owned(), "B".to_owned())]);
    types.write_all(b"/effort ultracode\r").expect("typed");
    until("on", || place.live().effort.as_deref() == Some("ultracode"));
    types.write_all(b"/effort high\r").expect("typed");
    until("off", || place.live().effort.as_deref() == Some("high"));
    let told = place.read("told");
    assert!(told.contains(r#""ultracode":true"#), "{told}");
    assert!(told.contains(r#""ultracode":false"#), "{told}");
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_newer_claude_keeps_the_level_of_effort_under_ultracode() {
    let place = Place::new("structured-ultracode");
    std::fs::write(place.0.join("version"), "2.1.284 (Claude Code)\n").expect("write");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("listed", || !place.live().models.is_empty());
    let model = place.live().models[0].clone();
    assert_eq!(model.efforts, ["high", "xhigh"]);
    assert!(model.ultracode);
    types.write_all(b"/ultracode on\r").expect("typed");
    until("on", || place.live().ultracode == Ultracode::On);
    types.write_all(b"/effort high\r").expect("typed");
    until("high", || place.live().effort.as_deref() == Some("high"));
    assert_eq!(place.live().ultracode, Ultracode::On);
    types.write_all(b"/ultracode off\r").expect("typed");
    until("off", || place.live().ultracode == Ultracode::Off);
    let told = place.read("told");
    assert!(told.contains(r#""settings":{"ultracode":true}"#), "{told}");
    assert!(
        told.contains(r#""settings":{"effortLevel":"high","ultracode":true}"#),
        "{told}"
    );
    assert!(told.contains(r#""settings":{"ultracode":false}"#), "{told}");
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn what_is_chosen_is_kept_and_a_plan_is_built_in_the_mode_before_it() {
    let place = Place::new("structured-options");
    let status = place.status();
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    types
        .write_all(b"/model nope\r/model opus\r/effort high\r/permissions acceptEdits\r")
        .expect("typed");
    until("choices", || {
        place.live().mode.as_deref() == Some("acceptEdits")
    });
    assert_eq!(place.live().model.as_deref(), Some("opus"));
    assert_eq!(place.live().effort.as_deref(), Some("high"));
    types.write_all(b"/plan make a plan\r").expect("typed");
    until("plan", || says(&status, "waiting"));
    assert_eq!(place.live().mode.as_deref(), Some("plan"));
    types.write_all(b"1").expect("typed");
    until("build", || {
        place.live().mode.as_deref() == Some("acceptEdits")
    });
    // Full access that Claude Code refuses is given here.
    types
        .write_all(b"/permissions bypassPermissions\rrm it\r")
        .expect("typed");
    until("retry", || {
        let live = place.live();
        !live.retries.is_empty() && matches!(live.activity, Some(super::Activity::Retrying(_)))
    });
    assert!(!permission_file(&status).exists());
    std::fs::write(place.0.join("go"), "go\n").expect("go");
    until("end of the turn", || says(&status, "done"));
    let session = place.read("tab.session");
    drop(types);
    talk.join().expect("joined").expect("talked");
    let record = place.read(&format!("structured/claude/{session}.json"));
    assert!(record.contains(r#""model":"opus""#), "{record}");
    assert!(record.contains(r#""mode":"bypassPermissions""#), "{record}");

    // Going on with it sets it so again.
    std::fs::remove_file(place.0.join("told")).expect("removed");
    let start = Start {
        resume: Some(session),
        ..place.start()
    };
    let (talk, types, _) = place.talk(start, &[]);
    until("choices", || {
        let told = place.read("told");
        told.contains(r#""model":"opus""#) && told.contains(r#""effortLevel":"high""#)
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn the_servers_and_the_context_are_said_when_asked() {
    let place = Place::new("structured-notes");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    let note = || place.live().note.unwrap_or_default();
    let order = |types: &mut io::PipeWriter, order: mcp::Order| {
        let words = serde_json::to_string(&Order::Mcp(order)).expect("written");
        types.write_all(&told(&words)).expect("ordered");
    };
    let docs = "docs".to_owned();
    types.write_all(b"/mcp\r").expect("typed");
    until("servers", || place.live().mcp.servers.len() == 2);
    let server = place.live().mcp.servers[1].clone();
    assert!(server.sign_in && server.state == mcp::State::NeedsAuth);
    let toggle = mcp::Order::Toggle {
        server: docs.clone(),
        enabled: false,
    };
    order(&mut types, toggle);
    until("refusal", || place.live().mcp.failure.is_some());
    let failure = place.live().mcp.failure.expect("failure");
    assert_eq!(failure, ("docs".to_owned(), "Not allowed".to_owned()));
    order(&mut types, mcp::Order::SignIn { server: docs });
    until("page", || place.live().mcp.sign_in.is_some());
    let sign_in = place.live().mcp.sign_in.expect("sign-in");
    assert_eq!(sign_in.url, "https://example.com/sign");
    assert!(sign_in.callback);
    // The browser comes back to the agent, which only another read tells.
    std::fs::write(place.0.join("signed"), "").expect("signed");
    until("signed in", || place.live().mcp.sign_in.is_none());
    assert_eq!(place.live().mcp.servers[1].state, mcp::State::Connected);
    types.write_all(b"/context\r").expect("typed");
    until("context", || note().contains("40 of 200 tokens"));
    assert!(note().contains("- Messages: 12"));
    let report = place.live().context.expect("report");
    assert_eq!((report.used, report.percentage()), (40, 20));
    types
        .write_all(&told(r#"{"stop_task":"b1"}"#))
        .expect("ordered");
    until("stopped", || {
        place
            .read("told")
            .contains(r#""subtype":"stop_task","task_id":"b1""#)
    });
    assert_eq!(report.categories[0].name, "Messages");
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn an_agent_that_ends_leaves_nothing_to_be_typed_into() {
    let place = Place::new("structured-end");
    crate::stand_in::write(place.0.join("claude"), "#!/bin/sh\nexit 3\n");
    let status = place.status();
    let (talk, types, screen) = place.talk(place.start(), &[]);
    until("end", || {
        says(&status, "done failed") || says(&status, "done")
    });
    until("words", || !place.live().errors.is_empty());
    drop(types);
    // It ends with the code of the agent, or with that of a write it could not make.
    let _ = talk.join().expect("joined");
    assert!(!screen.lock().expect("lock").is_empty());
}

/// An agent that says it takes messages, then ends at "die" while it answers and at "bye" after it answered.
const ENDS: &str = r#"#!/bin/sh
here=$(dirname "$0")
[ "$1" = --version ] && exit 0
printf '%s ' "$@" >> "$here/started-with"; echo >> "$here/started-with"
say() { printf '%s\n' "$1"; }
while read -r line; do
  printf '%s\n' "$line" >> "$here/told"
  case "$line" in
    *'"subtype":"initialize"'*)
      say '{"type":"control_response","response":{"subtype":"success","request_id":"orcxide-1","response":{}}}' ;;
    *'die'*)
      say '{"type":"system","subtype":"session_state_changed","state":"running"}'
      exit 1 ;;
    *'"type":"user"'*)
      say '{"type":"system","subtype":"session_state_changed","state":"running"}'
      say '{"type":"result","subtype":"success","is_error":false,"result":"ok"}'
      say '{"type":"system","subtype":"session_state_changed","state":"idle"}'
      case "$line" in *'bye'*) exit 0 ;; esac ;;
  esac
done
"#;

#[test]
fn an_agent_that_ended_is_started_again_by_the_next_message() {
    let place = Place::new("structured-again");
    crate::stand_in::write(place.0.join("claude"), ENDS);
    let (talk, mut types, screen) = place.talk(place.start(), &[]);
    let shown = || String::from_utf8_lossy(&screen.lock().expect("lock")).into_owned();
    let starts = || place.read("started-with").lines().count();
    until("start", || place.read("told").contains("initialize"));
    let mut send = |words: &str| {
        types
            .write_all(format!("\x1b[200~{words}\x1b[201~\r").as_bytes())
            .expect("typed");
    };
    // It ends while it answers: what was said stays, and it says that one can go on.
    send("die");
    until("error", || !place.live().errors.is_empty());
    assert!(
        place.live().errors[0].contains("stopped while this response was in progress"),
        "{:?}",
        place.live().errors
    );
    assert_eq!(starts(), 1);
    // The next message goes to a new process, which goes on with the conversation.
    send("bye");
    until("the answer", || place.read("told").contains("bye"));
    until("the end", || shown().contains("The agent ended."));
    assert_eq!(starts(), 2);
    let said = place.read("started-with");
    let (first, second) = said.split_once('\n').expect("two");
    let id = first
        .split(' ')
        .skip_while(|w| *w != "--session-id")
        .nth(1)
        .expect("an id");
    assert!(second.contains(&format!("--resume {id} ")), "{said}");
    assert!(place.live().errors.is_empty(), "{:?}", place.live().errors);
    // One that ended between turns is started again without a word of failure.
    send("more");
    until("a third", || place.read("told").contains("more"));
    assert_eq!(starts(), 3);
    drop(types);
    talk.join().expect("joined").expect("ended");
}

#[test]
fn an_agent_that_can_not_start_is_tried_again_with_the_next_message() {
    let place = Place::new("structured-no-start");
    crate::stand_in::write(place.0.join("claude"), "#!/bin/sh\nexit 3\n");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("words", || !place.live().errors.is_empty());
    let said = place.live().errors[0].clone();
    assert!(
        said.contains("Claude stopped before it finished starting.")
            && said.contains("Send your message to try again."),
        "{said}"
    );
    crate::stand_in::write(place.0.join("claude"), ENDS);
    types
        .write_all(b"\x1b[200~hello\x1b[201~\r")
        .expect("typed");
    until("the message", || place.read("told").contains("hello"));
    // It never had a conversation to go on with.
    assert!(!place.read("started-with").contains("--resume"));
    drop(types);
    talk.join().expect("joined").expect("ended");
}

#[test]
fn a_turn_without_a_sign_in_offers_one_and_the_next_starts_the_agent_again() {
    let place = Place::new("structured-sign-in");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("start", || place.read("told").contains("initialize"));
    let mut send = |words: &str| {
        types
            .write_all(format!("\x1b[200~{words}\x1b[201~\r").as_bytes())
            .expect("typed");
    };
    send("who am i");
    until("signed out", || place.live().signed_out);
    assert!(!place.read("started-with").contains("--resume"));
    // A new process reads the new sign-in.
    send("hello again");
    until("again", || place.read("started-with").contains("--resume"));
    until("cleared", || !place.live().signed_out);
    drop(types);
    talk.join().expect("joined").expect("ended");
}

#[test]
fn a_request_is_refused_with_what_to_do_instead() {
    let place = Place::new("structured-instead");
    let status = place.status();
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("start", || place.read("told").contains("initialize"));
    types
        .write_all(b"\x1b[200~rm it\x1b[201~\r")
        .expect("typed");
    until("asked", || {
        permission_file(&status).exists() && says(&status, "waiting")
    });
    let order = serde_json::to_string(&Order::Decline("keep it".to_owned())).expect("order");
    types.write_all(&told(&order)).expect("typed");
    until("answered", || {
        place.read("told").contains(r#""message":"keep it""#)
    });
    assert!(place.read("told").contains(r#""behavior":"deny""#));
    std::fs::write(place.0.join("go"), "go\n").expect("go");
    until("end of the turn", || says(&status, "done"));
    drop(types);
    talk.join().expect("joined").expect("ended");
}

#[test]
fn only_a_claude_that_knows_the_flag_is_asked_for_summaries() {
    use super::claude::takes_thinking_display;
    assert!(takes_thinking_display("2.1.94 (Claude Code)"));
    assert!(takes_thinking_display("3.0.0"));
    assert!(!takes_thinking_display("2.1.93 (Claude Code)"));
    assert!(!takes_thinking_display(""));
}

#[test]
fn a_form_of_a_server_is_asked_until_it_is_filled_in() {
    let place = Place::new("structured-form");
    let status = place.status();
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("start", || place.read("told").contains("initialize"));
    types.write_all(b"sign up\r").expect("typed");
    until("form", || question_file(&status).exists());
    let asked = || std::fs::read_to_string(question_file(&status)).unwrap_or_default();
    assert!(asked().contains("Who?"), "{}", asked());
    // The fields come as the form names them. The age alone leaves out the name, which is needed.
    let age = told(r#"[{"chosen":[],"other":""},{"chosen":[],"other":"7"}]"#);
    types.write_all(&age).expect("answered");
    until("asked again", || asked().contains("name needs an answer."));
    let both = told(r#"[{"chosen":[],"other":"Ann"},{"chosen":[],"other":"7"}]"#);
    types.write_all(&both).expect("answered");
    until("end of the turn", || says(&status, "done"));
    let told_it = place.read("told");
    assert!(
        told_it.contains(r#""response":{"action":"accept","content":{"name":"Ann","age":7}}"#),
        "{told_it}"
    );
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_form_of_a_server_is_turned_down_and_the_turn_goes_on() {
    let place = Place::new("structured-form-down");
    let status = place.status();
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    until("start", || place.read("told").contains("initialize"));
    types.write_all(b"sign up\r").expect("typed");
    until("form", || question_file(&status).exists());
    let order = serde_json::to_string(&Order::Dismiss).expect("written");
    types.write_all(&told(&order)).expect("ordered");
    until("end of the turn", || says(&status, "done"));
    let told = place.read("told");
    assert!(
        told.contains(r#""response":{"action":"decline"}"#),
        "{told}"
    );
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn claude_opens_as_a_structured_chat_when_new_agents_open_as_chats() {
    let mut launch = Launch {
        directory: None,
        id: Some("claude"),
        key: Some("claude".to_owned()),
        name: "Claude".to_owned(),
        program: "/bin/claude".into(),
        arguments: vec!["--model".to_owned(), "opus".to_owned()],
        head: 0,
        environment: Vec::new(),
        mcp_servers: Vec::new(),
        prompt: Some("mend it".to_owned()),
        host: None,
        custom: None,
    };
    let mut agents = AgentsConfig::default();
    let terminal = launch.clone();
    into_chat(&mut launch, &agents, "/bin/orcxide");
    assert_eq!(launch, terminal);
    agents.default_surface = Surface::Chat;
    into_chat(&mut launch, &agents, "/bin/orcxide");
    assert!(is_chat(&launch));
    assert_eq!(launch.program, Path::new("/bin/orcxide"));
    assert_eq!(launch.prompt, None);
    let expected = [
        "structured",
        "claude",
        "--prompt",
        "mend it",
        "--run",
        "/bin/claude",
        "--model",
        "opus",
    ];
    assert_eq!(launch.arguments, expected);
    assert_eq!(launch.head, expected.len());
    let mut arguments = launch.arguments.clone();
    add_prompt(&mut arguments, "carry on");
    assert_eq!(arguments[4..7], ["--prompt", "carry on", "--run"]);
}

#[test]
fn what_is_live_is_added_to_the_conversation_once() {
    use orcxide_core::{Aside, Message};
    let said = |from_user: bool, text: &str| Message {
        from_user,
        text: text.to_owned(),
        tool: false,
        call: None,
        pictures: Vec::new(),
        at: None,
        aside: None,
        record: None,
    };
    let mut live = Live {
        blocks: vec![super::live::Block {
            thought: false,
            text: "Yes, I".to_owned(),
        }],
        errors: vec!["It broke".to_owned()],
        ..Live::default()
    };
    let texts = |messages: &[Message]| messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>();
    let mut messages = vec![said(false, "Yes, I will"), said(true, "do")];
    live.add_to(&mut messages);
    assert_eq!(
        texts(&messages),
        ["Yes, I will", "do", "Yes, I", "It broke"]
    );
    assert_eq!(messages[3].aside, Some(Aside::Error));
    // Written down further than what is live.
    live.errors.clear();
    let mut messages = vec![said(true, "do"), said(false, "Yes, I will")];
    live.add_to(&mut messages);
    assert_eq!(texts(&messages), ["do", "Yes, I will"]);
}

/// The app server of Codex as far as the client talks to it.
const CODEX: &str = r#"#!/bin/sh
here=$(dirname "$0")
printf '%s\n' "$@" > "$here/started-with"
say() { printf '%s\n' "$1"; }
told() { say "{\"method\":\"$1\",\"params\":$2}"; }
done_turn() { told turn/completed "{\"threadId\":\"th-1\",\"turn\":{\"id\":\"t\",\"status\":\"$1\"}}"; }
while read -r line; do
  printf '%s\n' "$line" >> "$here/told"
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  result() { say "{\"id\":$id,\"result\":$1}"; }
  case "$line" in
    *'"method":"initialize"'*) result '{}' ;;
    *'"method":"model/list"'*)
      result '{"data":[{"model":"m-1","displayName":"One","supportedReasoningEfforts":[{"reasoningEffort":"low"}]},{"model":"m-2","hidden":true}]}' ;;
    *'"method":"thread/fork"'*)
      printf '%s\n' "$line" >> "$here/told"
      result '{"thread":{"id":"th-fork"},"model":"m-1"}' ;;
    *'"method":"thread/start"'*|*'"method":"thread/resume"'*)
      result '{"thread":{"id":"th-1"},"model":"m-1"}' ;;
    *'"method":"turn/start"'*)
      result '{}'
      told turn/started '{"threadId":"th-1","turn":{"id":"t"}}'
      case "$line" in
        *'warn me'*)
          told warning '{"threadId":"th-1","message":"Careful."}'
          told deprecationNotice '{"summary":"Old flag.","details":"Use the new one."}'
          told guardianWarning '{"threadId":"th-1","message":"Automatic approval review denied (x)"}'
          told model/rerouted '{"threadId":"th-1","turnId":"t","fromModel":"a","toModel":"b"}'
          told item/plan/delta '{"threadId":"th-1","itemId":"p","delta":"1. Look"}'
          ;;
        *'rm it'*)
          told item/agentMessage/delta '{"threadId":"th-1","itemId":"a","delta":"May "}'
          told item/agentMessage/delta '{"threadId":"th-1","itemId":"a","delta":"I"}'
          say '{"id":"ask","method":"item/commandExecution/requestApproval","params":{"threadId":"th-1","itemId":"c","command":"rm a"}}'
          read -r answer
          printf '%s\n' "$answer" >> "$here/told"
          say '{"id":"q","method":"item/tool/requestUserInput","params":{"threadId":"th-1","questions":[{"id":"which","header":"Pick","question":"Which?","options":[{"label":"A"},{"label":"B"}]}]}}'
          read -r answer
          printf '%s\n' "$answer" >> "$here/told"
          told thread/tokenUsage/updated '{"threadId":"th-1","tokenUsage":{"last":{"totalTokens":30},"modelContextWindow":120}}'
          done_turn completed ;;
      esac ;;
    *'"method":"thread/goal/get"'*) result '{"goal":null}' ;;
    *'"method":"thread/goal/set"'*)
      result '{}'
      case "$line" in *'"status":"paused"'*) status=paused ;; *) status=active ;; esac
      told thread/goal/updated "{\"threadId\":\"th-1\",\"goal\":{\"objective\":\"ship it\",\"status\":\"$status\",\"timeUsedSeconds\":3}}" ;;
    *'"method":"thread/goal/clear"'*)
      result '{"cleared":true}'
      told thread/goal/cleared '{"threadId":"th-1"}' ;;
    *'"method":"config/read"'*)
      enabled=true
      [ -f "$here/off" ] && enabled=false
      result "{\"config\":{\"mcp_servers\":{\"files\":{\"enabled\":$enabled}}},\"layers\":[{\"name\":{\"type\":\"user\"},\"config\":{\"mcp_servers\":{\"files\":{}}}}]}" ;;
    *'"method":"mcpServerStatus/list"'*'"cursor":"next"'*)
      result '{"data":[{"name":"docs","authStatus":"notLoggedIn"}]}' ;;
    *'"method":"mcpServerStatus/list"'*) result '{"data":[{"name":"files","tools":{"a":{}}}],"nextCursor":"next"}' ;;
    *'"method":"config/batchWrite"'*) : > "$here/off"; result '{}' ;;
    *'"method":"turn/steer"'*) result '{}' ;;
    *'"method":"turn/interrupt"'*) result '{}'; done_turn interrupted ;;
  esac
done
"#;

fn codex_lists_and_switches_servers(place: &Place, types: &mut io::PipeWriter) {
    types.write_all(b"/mcp\r").expect("typed");
    until("servers", || place.live().mcp.servers.len() == 2);
    let servers = place.live().mcp.servers;
    assert_eq!(servers[0].tools, Some(1));
    assert!(servers[0].toggle && servers[1].sign_in && !servers[1].toggle);
    let toggle = Order::Mcp(mcp::Order::Toggle {
        server: "files".to_owned(),
        enabled: false,
    });
    let toggle = serde_json::to_string(&toggle).expect("written");
    types.write_all(&told(&toggle)).expect("ordered");
    until("off", || {
        place.live().mcp.servers[0].state == mcp::State::Disabled
    });
    assert!(
        place
            .read("told")
            .contains(r#""keyPath":"mcp_servers.files.enabled""#)
    );
}

#[test]
fn what_codex_warns_of_is_said_and_a_plan_streams() {
    let place = Place::new("structured-notices");
    crate::stand_in::write(place.0.join("claude"), CODEX);
    let mut start = place.start();
    start.agent = "codex".to_owned();
    let (talk, mut types, _) = place.talk(start, &[]);
    until("thread", || place.read("told").contains("thread/start"));
    types
        .write_all(b"\x1b[200~warn me\x1b[201~\r")
        .expect("typed");
    until("plan", || !place.live().blocks.is_empty());
    until("notices", || place.live().notices.len() == 3);
    let live = place.live();
    assert_eq!(live.blocks[0].text, "1. Look");
    assert_eq!(
        live.notices,
        [
            "Careful.",
            "Old flag.\n\nUse the new one.",
            "Codex switched models: a → b."
        ]
    );
    drop(types);
    talk.join().expect("joined").expect("ended");
}

#[test]
fn codex_forks_a_thread_after_a_turn() {
    let place = Place::new("structured-codex-fork");
    crate::stand_in::write(place.0.join("claude"), CODEX);
    let start = Start {
        agent: "codex".to_owned(),
        resume: Some("th-1".to_owned()),
        fork: Some("turn-1".to_owned()),
        ..place.start()
    };
    let (talk, types, _) = place.talk(start, &[]);
    until("fork", || place.read("told").contains("thread/fork"));
    let told_it = place.read("told");
    assert!(told_it.contains(r#""lastTurnId":"turn-1""#), "{told_it}");
    assert!(told_it.contains(r#""threadId":"th-1""#), "{told_it}");
    until("kept", || {
        std::fs::read_to_string(crate::status::session_file(&place.status()))
            .is_ok_and(|id| id.trim() == "th-fork")
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
}

/// `/goal` sets the goal of the thread, the buttons change it, and what Codex says of it is kept.
fn codex_keeps_a_goal(place: &Place, types: &mut io::PipeWriter) {
    use super::goal::Change;

    let status = || place.live().goal.map(|goal| goal.status);
    types.write_all(b"/goal ship it\r").expect("typed");
    until("goal", || status().as_deref() == Some("active"));
    let goal = place.live().goal.expect("a goal");
    assert_eq!((goal.objective.as_str(), goal.own), ("ship it", false));
    let pause = serde_json::to_string(&super::session::Order::Goal(Change::Pause)).expect("json");
    types.write_all(&told(&pause)).expect("ordered");
    until("paused", || status().as_deref() == Some("paused"));
    types.write_all(b"/goal clear\r").expect("typed");
    until("cleared", || place.live().goal.is_none());
    let told_it = place.read("told");
    assert!(told_it.contains(r#""objective":"ship it""#), "{told_it}");
    assert!(told_it.contains("thread/goal/clear"), "{told_it}");
}

#[test]
fn codex_is_driven_over_its_app_server() {
    let place = Place::new("structured-codex");
    crate::stand_in::write(place.0.join("claude"), CODEX);
    let status = place.status();
    let start = Start {
        agent: "codex".to_owned(),
        ..place.start()
    };
    let arguments = [
        "-c",
        "approval_policy=never",
        "-c",
        "model_verbosity=low",
        "-a",
        "on-request",
        "-s",
        "read-only",
    ];
    let (talk, mut types, _) = place.talk(start, &arguments);
    until("thread", || {
        let live = place.live();
        !live.models.is_empty() && live.model.is_some()
    });
    let started = place.read("started-with");
    assert_eq!(
        started.lines().collect::<Vec<_>>(),
        ["-c", "model_verbosity=low", "app-server"]
    );
    let told_it = place.read("told");
    assert!(told_it.contains(r#""sandbox":"read-only""#), "{told_it}");
    assert_eq!(place.live().model.as_deref(), Some("m-1"));
    assert_eq!(place.live().models.len(), 1);

    types.write_all(b"rm it\r").expect("typed");
    until("request", || says(&status, "waiting"));
    assert_eq!(place.read("tab.session"), "th-1");
    assert!(place.0.join("structured/codex/th-1.json").is_file());
    until("words", || {
        place
            .live()
            .blocks
            .first()
            .is_some_and(|b| b.text == "May I")
    });
    assert!(
        std::fs::read_to_string(permission_file(&status))
            .expect("asked")
            .contains("rm a")
    );
    types.write_all(b"1").expect("typed");
    until("question", || question_file(&status).exists());
    types
        .write_all(&told(r#"[{"chosen":[0],"other":""}]"#))
        .expect("answered");
    until("end of the turn", || says(&status, "done"));
    let told_it = place.read("told");
    until("context", || {
        place.live().context.is_some_and(|c| c.percentage() == 25)
    });
    assert!(told_it.contains(r#""decision":"accept""#), "{told_it}");
    assert!(
        told_it.contains(r#""answers":{"which":{"answers":["A"]}}"#),
        "{told_it}"
    );

    codex_lists_and_switches_servers(&place, &mut types);
    codex_keeps_a_goal(&place, &mut types);

    // A new thread is opened in the place of this one.
    types.write_all(b"/clear\r").expect("typed");
    until("thread", || {
        place
            .read("told")
            .matches(r#""method":"thread/start""#)
            .count()
            == 2
    });
    until("remembered", || place.live().earlier.len() == 1);
    types
        .write_all(b"/effort low\r/plan wait\r")
        .expect("typed");
    until("turn", || says(&status, "working"));
    until("start", || place.read("told").contains(r#""mode":"plan""#));
    types.write_all(b"and more\r").expect("typed");
    until("steer", || {
        place.read("told").contains(r#""expectedTurnId":"t""#)
    });
    types.write_all(b"\x1b").expect("typed");
    until("stop", || says(&status, "done"));
    assert!(place.live().interrupted);
    assert!(place.read("told").contains(r#""effort":"low""#));
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_bot_is_told_beside_the_words_what_its_hooks_would_tell_it() {
    let place = Place::new("structured-bot-context");
    let bots = orcxide_core::Bots::new(place.0.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let bot = bots.create("Scout", settings.clone()).expect("bot");
    bots.create("Rex", settings).expect("bot");
    let home = orcxide_core::HomeChat {
        agent: "claude".to_owned(),
        tab: Some(place.status()),
        session: None,
    };
    home.write(&bot.home).expect("kept");
    let note = orcxide_core::ResultNote {
        run: "1".to_owned(),
        automation: "nightly".to_owned(),
        finished: true,
        result: "All is well.".to_owned(),
        ..orcxide_core::ResultNote::default()
    };
    orcxide_core::ChatResults::new(&bot.home)
        .leave(note)
        .expect("left");
    let start = Start {
        bots: Some(bots),
        bot: Some(bot.folder),
        ..place.start()
    };
    let core = Core::new(start, Box::new(Vec::new()), Box::new(Vec::new()));
    let told = core.told("ask @Rex");
    assert!(told.contains("nightly, finished: All is well.]"), "{told}");
    assert!(told.contains("Rex is the user's orcxide bot"), "{told}");
    assert_eq!(orcxide_core::without_context(&told), "ask @Rex");
    // The notes are read once, and a command goes as it is.
    assert_eq!(core.told("go on"), "go on");
    assert_eq!(core.told("/compact @Rex"), "/compact @Rex");
}

#[test]
fn a_bot_of_codex_is_given_its_preamble_over_the_app_server() {
    let place = Place::new("structured-codex-bot");
    crate::stand_in::write(place.0.join("claude"), CODEX);
    let bots = orcxide_core::Bots::new(place.0.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "codex".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let bot = bots.create("Rex", settings).expect("bot");
    let file = bots.write_preamble(&bot).expect("written");
    let (given, _) = orcxide_core::bot_instructions(Some("codex"), &file);
    let arguments: Vec<&str> = given.iter().map(String::as_str).collect();
    let start = Start {
        agent: "codex".to_owned(),
        bots: Some(bots),
        bot: Some(bot.folder),
        ..place.start()
    };
    let (talk, types, _) = place.talk(start, &arguments);
    until("thread", || place.read("told").contains("thread/start"));
    let told_it = place.read("told");
    assert!(
        told_it.contains(r#""developerInstructions":"You are Rex,"#),
        "{told_it}"
    );
    assert!(
        !place
            .read("started-with")
            .contains("developer_instructions")
    );
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn a_turn_of_a_group_chat_is_given_over_the_protocol_and_its_last_message_is_the_reply() {
    let place = Place::new("structured-group");
    let bots = orcxide_core::Bots::new(place.0.join("bots"));
    let settings = orcxide_core::BotSettings {
        agent: "claude".to_owned(),
        model: None,
        effort: None,
        work: orcxide_core::OwnWork::default(),
        directory: None,
        permissions: None,
        project: None,
        paused: false,
        muted: false,
        notifications: orcxide_core::BotNotifications::default(),
        secret_grants: Vec::new(),
        items_stale: None,
    };
    let bot = bots.create("Rex", settings.clone()).expect("bot");
    bots.create("Scout", settings).expect("bot");
    let groups = bots.groups();
    let members = ["rex".to_owned(), "scout".to_owned()];
    let id = groups
        .create("Duo", &members, orcxide_core::ReplyMode::Mentions)
        .expect("made");
    let turn = |post: &str, at| {
        groups
            .post(id, None, post, &[], &bots.list(), at)
            .expect("posted");
        let words = groups.take_turn(id, None, &bot, true).expect("taken");
        let words = words.expect("owed");
        assert!(!words.contains("bot group reply"), "{words}");
        let file = place.0.join(format!("turn-{at}"));
        std::fs::write(&file, words).expect("written");
        Turn {
            room: Room {
                group: id,
                thread: None,
            },
            file,
        }
    };
    let replies = || {
        let group = groups.list().expect("read").remove(0);
        let from_rex = group.messages.into_iter().filter(|m| m.from.is_some());
        from_rex.map(|m| m.text).collect::<Vec<_>>()
    };
    let first = turn("@Rex look", 1);
    let start = Start {
        prompt: Some(std::fs::read_to_string(&first.file).expect("read")),
        turn: Some(first),
        bots: Some(bots.clone()),
        bot: Some("rex".to_owned()),
        ..place.start()
    };
    let (talk, mut types, _) = place.talk(start, &[]);
    until("reply", || replies() == ["Looked."]);
    let order = serde_json::to_string(&Order::Turn(turn("@Rex again", 2))).expect("written");
    types.write_all(&told(&order)).expect("ordered");
    until("second reply", || replies() == ["Looked.", "Looked."]);
    drop(types);
    talk.join().expect("joined").expect("talked");
}

/// `/clear` of Claude Code starts it anew, on a conversation that names what was left, as in Orca.
#[test]
fn the_goal_of_claude_is_followed_from_what_it_says_of_it() {
    use super::goal::Change;

    let place = Place::new("structured-goal");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    let status = place.status();
    until("ready", || says(&status, "done"));
    types.write_all(b"/goal ship it\r").expect("typed");
    until("met", || {
        place
            .live()
            .goal
            .is_some_and(|goal| goal.status == "complete")
    });
    let goal = place.live().goal.expect("a goal");
    assert_eq!(
        (goal.checks, goal.last_check.as_deref(), goal.own),
        (1, Some("not yet"), true)
    );
    let clear = serde_json::to_string(&super::session::Order::Goal(Change::Clear)).expect("json");
    types.write_all(&told(&clear)).expect("ordered");
    until("cleared", || place.live().goal.is_none());
    assert!(place.read("told").contains("/goal clear"));
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn the_phases_and_agents_of_a_workflow_of_claude_are_followed() {
    let place = Place::new("structured-workflow");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    let status = place.status();
    until("ready", || says(&status, "done"));
    types.write_all(b"fan out\r").expect("typed");
    until("over", || {
        place
            .live()
            .workflows
            .first()
            .is_some_and(|run| run.failed == Some(false))
    });
    let run = place.live().workflows.remove(0);
    assert_eq!(
        (run.name.as_str(), run.phases.len(), run.agents.len()),
        ("Review", 1, 1)
    );
    assert_eq!(run.agents[0].state, super::workflow::State::Stopped);
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn claude_has_its_artifact_tool_only_when_the_setting_is_on() {
    // What the user set for the agent would stand.
    if std::env::var_os(super::claude::ARTIFACT).is_some() {
        return;
    }
    for (artifacts, said) in [(false, "0"), (true, "1")] {
        let place = Place::new("structured-artifacts");
        let start = Start {
            artifacts,
            ..place.start()
        };
        let (talk, types, _) = place.talk(start, &[]);
        until("started", || place.read("artifact").trim() == said);
        drop(types);
        talk.join().expect("joined").expect("talked");
    }
}

#[test]
fn a_cleared_claude_starts_anew_and_remembers_what_it_left() {
    let place = Place::new("structured-clear");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    let status = place.status();
    until("ready", || says(&status, "done"));
    types.write_all(b"shared group\r").expect("typed");
    until("turn", || {
        session_file(&status).exists() && place.read("told").contains("shared group")
    });
    until("over", || says(&status, "done"));
    let first = std::fs::read_to_string(session_file(&status)).expect("kept");
    std::fs::remove_file(place.0.join("started-with")).expect("removed");
    types.write_all(b"/clear\r").expect("typed");
    until("another process", || {
        place.read("started-with").contains("--session-id")
    });
    until("cleared", || {
        place.live().earlier == std::slice::from_ref(&first)
            && std::fs::read_to_string(session_file(&status)).is_ok_and(|id| id != first)
    });
    // The words of the command are not told to the agent.
    assert!(!place.read("told").contains("/clear"));
    assert!(!place.read("started-with").contains("--resume"));
    let second = std::fs::read_to_string(session_file(&status)).expect("kept");
    let record = place.0.join(format!("structured/claude/{second}.json"));
    // The record is written after the id of the conversation.
    until("a record", || {
        std::fs::read_to_string(&record).is_ok_and(|text| text.contains(&first))
    });
    drop(types);
    talk.join().expect("joined").expect("talked");

    // Nothing was said since, so that going on with it starts a conversation anew that still names what was left.
    std::fs::remove_file(place.0.join("started-with")).expect("removed");
    let mut start = place.start();
    start.resume = Some(second);
    let (talk, types, _) = place.talk(start, &[]);
    until("started", || {
        place.read("started-with").contains("--session-id")
    });
    assert!(!place.read("started-with").contains("--resume"));
    until("remembered", || {
        place.live().earlier == std::slice::from_ref(&first)
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
}

#[test]
fn the_tasks_of_the_sub_agents_that_run_are_kept_by_their_calls() {
    let place = Place::new("structured-tasks");
    let (talk, mut types, _) = place.talk(place.start(), &[]);
    types.write_all(b"spawn two\r").expect("typed");
    // A command in the background is not a sub-agent, and one that ended is no longer kept.
    until("tasks", || {
        place.live().tasks == [("t3".to_owned(), "a2".to_owned())]
    });
    drop(types);
    talk.join().expect("joined").expect("talked");
}
