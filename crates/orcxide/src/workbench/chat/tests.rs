//! The chat, with a program in the place of Claude Code and a conversation written for it.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::Root;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point, px, size,
};

use orcxide_terminal::SpawnOptions;

use super::{click_selector, git, wait_for, workbench};
use crate::backend::Backend;
use crate::config::{ChatConfig, ChatWidth, FontConfig, SendShortcut};
use crate::groups::{Item, Side};
use crate::workbench::Workbench;
use crate::workbench::chat::idle::Stake;

pub(super) struct Place {
    pub root: PathBuf,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The chat of a stand-in that runs `script` after saying which conversation it holds, `said`.
pub(super) fn chat<'a>(
    name: &str,
    said: &str,
    script: &str,
    cx: &'a mut TestAppContext,
) -> (Place, Entity<Workbench>, &'a mut VisualTestContext) {
    chat_in(name, said, script, (workbench, None), cx)
}

/// Opens the window of a test.
type Window = for<'a> fn(&'a mut TestAppContext) -> (Entity<Workbench>, &'a mut VisualTestContext);

fn chat_in<'a>(
    name: &str,
    said: &str,
    script: &str,
    (window, directory): (Window, Option<PathBuf>),
    cx: &'a mut TestAppContext,
) -> (Place, Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(project.join("s-9.jsonl"), said).expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let script = format!(
        "#!/bin/sh\nprintf s-9 > \"${{ORCXIDE_STATUS%.*}}.session\"\nprintf '\\033[?2004h'\necho started\n{script}\n"
    );
    crate::stand_in::write(root.join("bin/claude"), &script);
    let (view, cx) = window(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let mut launch = workbench.launches().remove(0);
            launch.directory = directory.or(launch.directory);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    (Place { root }, view, cx)
}

/// Grok keeps its conversation in another way, and is shown as a chat too, as in Orca.
#[gpui_kit::test]
fn the_conversation_of_grok_is_shown_as_a_chat(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-grok-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let session = root.join("grok/sessions/g/s-9");
    std::fs::create_dir_all(&session).expect("directory");
    std::fs::write(session.join("summary.json"), r#"{"info":{"id":"s-9"}}"#).expect("write");
    std::fs::write(
        session.join("chat_history.jsonl"),
        "{\"type\":\"user\",\"content\":\"mend it\"}\n{\"type\":\"assistant\",\"content\":\"Mended\"}\n",
    )
    .expect("write");
    let place = Place { root: root.clone() };
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    crate::stand_in::write(
        root.join("bin/grok"),
        "#!/bin/sh\nprintf s-9 > \"${ORCXIDE_STATUS%.*}.session\"\necho started\ncat\n",
    );
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    let shows = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref();
            chat.is_some_and(|chat| chat.messages.iter().any(|m| m.text == "Mended"))
        })
    };
    let until = Instant::now() + Duration::from_secs(10);
    while !shows(&view, cx) {
        assert!(Instant::now() < until, "the chat was not read");
        cx.executor().advance_clock(Duration::from_secs(1));
    }
    drop(place);
}

/// An agent that is driven over the protocol opens as a chat of its record, and is allowed from its card.
#[gpui_kit::test]
fn an_agent_over_the_protocol_opens_as_a_chat_and_is_allowed_from_its_card(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/grok"), "#!/bin/sh\nexit 0\n");
    // In the place of this program as the client of the protocol: it keeps a record and asks.
    let script = r#"#!/bin/sh
echo "$*" > ROOT/arguments
beside="${ORCXIDE_STATUS%.*}"
echo '{"type":"chunk","role":"assistant","text":"May I"}' > ROOT/record.jsonl
printf ROOT/record.jsonl > "$beside.acp"
echo '{"tool_name":"Bash","tool_input":{"command":"rm a"},"always":true}' > "$beside.permission"
printf waiting > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
dd bs=1 count=1 of=ROOT/key 2>/dev/null
cat
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let shows = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        let said = view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref();
            chat.is_some_and(|chat| chat.messages.iter().any(|m| m.text == "May I"))
        });
        said && cx.debug_bounds("allow-always").is_some()
    };
    let until = Instant::now() + Duration::from_secs(10);
    while !shows(&view, cx) {
        assert!(Instant::now() < until, "no card");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(10));
    }
    let arguments = std::fs::read_to_string(root.join("arguments")).expect("started");
    assert!(
        arguments.starts_with("acp grok --full-access -- "),
        "{arguments}"
    );
    click_selector("allow-always", cx);
    let until = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(root.join("key")).map_or(true, |key| key != "2") {
        assert!(Instant::now() < until, "the key was not sent");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    // What was answered stays in the conversation, and opens to what was asked for.
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("receipt-0").is_some());
    click_selector("receipt-0", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("receipt-detail-0").is_some());
    drop(place);
}

/// The button for a copy in a terminal can be put away in the settings.
fn the_copy_button_can_be_put_away(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    assert!(cx.debug_bounds("open-terminal-copy").is_some());
    let button = |on, cx: &mut VisualTestContext| {
        view.update(cx, |workbench, cx| {
            workbench.prefs.chat.continue_in_terminal_button = on;
            cx.notify();
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.run_until_parked();
        cx.debug_bounds("open-terminal-copy").is_some()
    };
    assert!(!button(false, cx));
    assert!(button(true, cx));
}

/// Claude in a structured chat: what is still coming is shown after what it wrote down, and a question is answered
/// to the client as it was chosen.
#[gpui_kit::test]
fn a_structured_chat_shows_what_is_coming_and_answers_the_client(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-structured-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(
        project.join("s-9.jsonl"),
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"which one\"}}\n",
    )
    .expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexit 0\n");
    // In the place of this program as the client of the chat.
    let script = r#"#!/bin/sh
echo "$*" > ROOT/arguments
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
echo '{"blocks":[{"thought":false,"text":"Let me ask"}]}' > "$beside.live"
echo '{"questions":[{"question":"Which?","options":[{"label":"A"},{"label":"B"}]}]}' > "$beside.ask"
printf waiting > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
cat > ROOT/key
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let shows = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        let said = view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref();
            chat.is_some_and(|chat| {
                let texts: Vec<&str> = chat.messages.iter().map(|m| m.text.as_str()).collect();
                texts == ["which one", "Let me ask"]
            })
        });
        said && cx.debug_bounds("answer-0-1").is_some()
    };
    let until = Instant::now() + Duration::from_secs(10);
    while !shows(&view, cx) {
        assert!(Instant::now() < until, "no question");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(10));
    }
    the_copy_button_can_be_put_away(&view, cx);
    let arguments = std::fs::read_to_string(root.join("arguments")).expect("started");
    assert!(
        arguments.starts_with("structured claude --run ") && !arguments.contains("--settings"),
        "{arguments}"
    );
    click_selector("fold-question", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("answer-0-1").is_none());
    assert!(cx.debug_bounds("submit-answer").is_none());
    click_selector("fold-question", cx);
    cx.refresh().expect("drawn");
    click_selector("answer-0-1", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    // From the card, Escape folds it.
    press(cx, "escape");
    assert!(cx.debug_bounds("answer-0-1").is_none());
    click_selector("fold-question", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("attach-answer-0").is_some());
    let note = root.join("note.txt");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.add_answer_files(0, vec![note.clone(), note.clone()], cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("answer-file-0-0").is_some());
    assert!(cx.debug_bounds("answer-file-0-1").is_none());
    click_selector("submit-answer", cx);
    let until = Instant::now() + Duration::from_secs(10);
    let lines = format!("B\n\nAttached file: \"{}\"", note.display());
    let other = serde_json::to_string(&lines).expect("written");
    let told = format!(r#"orcxide;[{{"chosen":[],"other":{other}}}]"#);
    while !std::fs::read_to_string(root.join("key")).is_ok_and(|key| key.contains(&told)) {
        assert!(Instant::now() < until, "the answer was not sent");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(place);
}

#[gpui_kit::test]
fn words_typed_where_a_permission_is_asked_refuse_it_and_outlive_a_reload(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(
        project.join("s-9.jsonl"),
        "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"build it\"}}\n",
    )
    .expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexit 0\n");
    // In the place of this program as the client of the chat.
    let script = r#"#!/bin/sh
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
echo '{"tool_name":"Bash","tool_input":{"command":"make"},"direct":true}' > "$beside.permission"
stty -echo -icanon
printf '\033[?2004h'
printf waiting > "$ORCXIDE_STATUS"
cat > ROOT/key
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let shows = |selector: &'static str, cx: &mut VisualTestContext| {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            cx.refresh().expect("drawn");
            if cx.debug_bounds(selector).is_some() {
                return;
            }
            assert!(Instant::now() < until, "no {selector}");
            cx.executor().advance_clock(Duration::from_secs(1));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // The card of Claude shows as soon as it waits, and gets its field once the request is read.
    shows("instead", cx);
    // The field takes what is typed without being clicked.
    cx.simulate_input("use ninja");
    shows("deny-and-send", cx);
    assert!(cx.debug_bounds("allow").is_none());
    let words = std::fs::read_dir(root.join("status"))
        .expect("status")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.extension().is_some_and(|e| e == "words"))
        .expect("kept");
    let reload = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.reload_instead(window, cx));
        });
    };
    reload(cx);
    shows("deny-and-send", cx);
    let height = |name, cx: &mut VisualTestContext| cx.debug_bounds(name).expect(name).size.height;
    assert_eq!(height("cancel-words", cx), height("deny-and-send", cx));
    click_selector("cancel-words", cx);
    shows("allow", cx);
    assert!(!words.exists());
    reload(cx);
    shows("allow", cx);
    assert!(cx.debug_bounds("deny-and-send").is_none());
    click_selector("deny", cx);
    drop(place);
}

/// `/mcp` opens the tray of a structured chat, whose buttons order the client; the page of a sign-in that was asked
/// for is opened.
#[gpui_kit::test]
fn a_structured_chat_says_how_long_it_works_and_what_it_does(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-progress-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(
        project.join("s-9.jsonl"),
        "{\"type\":\"user\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"which one\"}}\n",
    )
    .expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexit 0\n");
    // In the place of this program as the client of the chat.
    let script = r#"#!/bin/sh
echo "$*" > ROOT/arguments
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
echo '{"activity":"Compacting"}' > "$beside.live"
printf working > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
cat > ROOT/key
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        if cx.debug_bounds("activity-line").is_some() && cx.debug_bounds("turn-line-0").is_some() {
            break;
        }
        assert!(Instant::now() < until, "no progress lines");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(10));
    }
    let activity = view.update(cx, |w, _| w.chat.as_ref().and_then(|chat| chat.activity));
    assert_eq!(activity, Some(crate::structured::Activity::Compacting));
    drop(place);
}

#[gpui_kit::test]
fn a_chat_that_is_not_signed_in_offers_the_sign_in(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-sign-in-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(
        project.join("s-9.jsonl"),
        "{\"type\":\"user\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"which one\"}}\n",
    )
    .expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(
        root.join("bin/claude"),
        &format!(
            "#!/bin/sh\n[ \"$1 $2\" = \"auth login\" ] && mkdir -p {0}/claude && echo > {0}/claude/.credentials.json\n",
            root.display()
        ),
    );
    // In the place of this program as the client of the chat.
    let script = r#"#!/bin/sh
echo "$*" > ROOT/arguments
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
echo '{"signed_out":true}' > "$beside.live"
printf done > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
cat > ROOT/key
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let until = Instant::now() + Duration::from_secs(20);
    while cx.debug_bounds("chat-sign-in").is_none() {
        assert!(Instant::now() < until, "no sign-in row");
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.shell = Some(("sh".to_owned(), Vec::new()));
        });
    });
    click_selector("chat-sign-in", cx);
    while !root.join("claude/.credentials.json").exists() {
        assert!(Instant::now() < until, "the sign-in did not run");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.update(|window, cx| view.update(cx, |workbench, cx| workbench.show_tab(1, window, cx)));
    while cx.debug_bounds("chat-signed-in").is_none() {
        assert!(Instant::now() < until, "not said to be signed in");
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(place);
}

#[gpui_kit::test]
fn the_servers_of_a_structured_chat_are_listed_and_signed_in_to(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexit 0\n");
    let script = r#"#!/bin/sh
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
echo '{"context":{"used":50,"window":200,"categories":[{"name":"Messages","tokens":40}]},"mcp":{"read":true,"servers":[{"name":"docs","state":"needs-auth","source":"user","sign_in":true,"toggle":true}]}}' > "$beside.live"
printf done > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
cat > ROOT/key
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let until = |cx: &mut VisualTestContext,
                 what: &str,
                 done: &mut dyn FnMut(&mut VisualTestContext) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(cx) {
            assert!(Instant::now() < end, "{what}");
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.refresh().expect("drawn");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    until(cx, "no chat", &mut |cx| {
        view.update(cx, |workbench, _| workbench.chat.is_some())
            && std::fs::read_dir(root.join("status")).is_ok_and(|mut files| {
                files.any(|f| f.is_ok_and(|f| f.path().extension().is_some_and(|e| e == "live")))
            })
    });
    // The ring is the report of the agent, which shows its parts.
    until(cx, "no ring", &mut |cx| {
        cx.debug_bounds("context-ring").is_some()
    });
    click_selector("context-ring", cx);
    until(cx, "no breakdown", &mut |cx| {
        cx.debug_bounds("context-card").is_some()
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            assert!(workbench.open_mcp_tray(window, cx));
        });
    });
    until(cx, "no server", &mut |cx| {
        cx.debug_bounds("mcp-sign-in-0").is_some()
    });
    click_selector("mcp-sign-in-0", cx);
    let sent =
        |what: &str| std::fs::read_to_string(root.join("key")).is_ok_and(|key| key.contains(what));
    until(cx, "no order", &mut |_| {
        sent(r#"orcxide;{"mcp":{"sign_in":{"server":"docs"}}}"#)
    });
    click_selector("mcp-close", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("mcp-tray").is_none());
    drop(place);
}

/// The field of a structured chat offers the commands of its client, and keeps those that would be lost in it.
#[gpui_kit::test]
fn a_structured_chat_takes_its_own_commands(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-commands-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexit 0\n");
    let script = r#"#!/bin/sh
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
printf working > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
cat > ROOT/key
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let until = Instant::now() + Duration::from_secs(10);
    while !root.join("key").exists() || !view.update(cx, |workbench, _| workbench.chat.is_some()) {
        assert!(Instant::now() < until, "no chat");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.refresh().expect("drawn");
    let offered = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref().expect("chat");
            let offers = chat.composer.offered.iter();
            offers.map(|offer| offer.insert.clone()).collect::<Vec<_>>()
        })
    };
    cx.simulate_input("/");
    let menu = offered(cx);
    assert!(menu.contains(&"/clear".to_owned()), "{menu:?}");
    assert!(!menu.contains(&"/status".to_owned()), "{menu:?}");
    // Under a turn the conversation is not cleared: the words stay.
    cx.simulate_input("clear");
    cx.simulate_keystrokes("escape enter");
    cx.run_until_parked();
    assert_eq!(super::chat_typed(&view, cx), "/clear");
    cx.simulate_keystrokes("ctrl-a backspace");
    // A model is chosen in the field, and the client is told.
    cx.simulate_input("/model");
    cx.simulate_keystrokes("escape enter");
    assert_eq!(super::chat_typed(&view, cx), "/model ");
    assert!(offered(cx).contains(&"opus".to_owned()));
    cx.simulate_input("Opus");
    cx.simulate_keystrokes("escape enter");
    let until = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(root.join("key")).is_ok_and(|key| key.contains("/model opus")) {
        assert!(Instant::now() < until, "the model was not sent");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let typed = std::fs::read_to_string(root.join("key")).expect("keys");
    assert!(!typed.contains("/clear"), "{typed:?}");
    drop(place);
}

/// `/btw` of a structured chat starts a copy of the conversation that is asked the question, set as the chat is.
#[gpui_kit::test]
fn a_side_question_of_a_structured_chat_goes_to_a_copy_of_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-btw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    let said = [
        r#"{"type":"user","uuid":"1","sessionId":"s-9","message":{"role":"user","content":"mend it"}}"#,
        r#"{"type":"assistant","uuid":"2","sessionId":"s-9","message":{"content":[{"type":"text","text":"Mended"}]}}"#,
    ]
    .join("\n");
    std::fs::write(project.join("s-9.jsonl"), said + "\n").expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let place = Place { root: root.clone() };
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexit 0\n");
    let script = r#"#!/bin/sh
echo "$*" >> ROOT/arguments
beside="${ORCXIDE_STATUS%.*}"
: > "$beside.structured"
printf s-9 > "$beside.session"
echo '{"model":"opus"}' > "$beside.live"
printf done > "$ORCXIDE_STATUS"
stty -echo -icanon
printf '\033[?2004h'
cat > /dev/null
"#
    .replace("ROOT", &root.to_string_lossy());
    crate::stand_in::write(root.join("client"), &script);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.hook_program = root.join("client").to_string_lossy().into_owned();
            workbench.agents.default_surface = crate::config::Surface::Chat;
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    let shows = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref();
            chat.is_some_and(|chat| chat.messages.iter().any(|m| m.text == "Mended"))
        })
    };
    let until = Instant::now() + Duration::from_secs(10);
    while !shows(&view, cx) {
        assert!(Instant::now() < until, "the chat was not read");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = || std::fs::read_to_string(root.join("arguments")).unwrap_or_default();
    let until = Instant::now() + Duration::from_secs(10);
    let taken = loop {
        let taken = cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.fork_command("/btw why so", window, cx)
            })
        });
        if taken {
            break taken;
        }
        assert!(Instant::now() < until, "not taken");
    };
    assert!(taken);
    let until = Instant::now() + Duration::from_secs(10);
    while started().lines().count() < 2 {
        assert!(Instant::now() < until, "no copy");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = started();
    let copy = started.lines().nth(1).expect("copy");
    assert!(
        copy.starts_with("structured claude --resume ") && copy.contains("--prompt why so --run"),
        "{copy}"
    );
    drop(place);
}

/// What came while the reader was in another window is marked until they write.
#[gpui_kit::test]
fn what_came_while_the_reader_was_away_is_marked(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-new-mark", TOOLS, "cat", cx);
    let look = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.read_chat(window, cx);
                workbench.mark_new_rows(window, cx);
            });
        });
        drawn(cx);
    };
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let until = Instant::now() + Duration::from_secs(10);
    while view.read_with(cx, |w, _| {
        w.chat.as_ref().is_none_or(|c| c.messages.is_empty())
    }) {
        assert!(Instant::now() < until, "not read");
        look(&view, cx);
        std::thread::sleep(Duration::from_millis(10));
    }
    look(&view, cx);
    assert!(cx.debug_bounds("new-mark").is_none());

    cx.deactivate_window();
    look(&view, cx);
    goes_on(&place.root, &view, cx);
    look(&view, cx);
    assert!(
        cx.debug_bounds("new-mark").is_none(),
        "nobody is there to see it"
    );
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    look(&view, cx);
    assert!(cx.debug_bounds("new-mark").is_some());

    cx.simulate_input("thanks");
    drawn(cx);
    assert!(cx.debug_bounds("new-mark").is_none());
}

const TOOLS: &str = concat!(
    r#"{"type":"user","message":{"content":"mend it"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"a.rs","old_string":"old","new_string":"new"}},{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"make"}}]}}"#,
    "\n",
    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":"built","is_error":false}]}}"#,
    "\n",
);

#[gpui_kit::test]
fn a_tool_opens_to_its_changes_or_output(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-tools", TOOLS, "cat", cx);
    let calls = cx.read_entity(&view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        chat.messages
            .iter()
            .filter_map(|m| m.call.as_deref().cloned())
            .collect::<Vec<_>>()
    });
    assert_eq!(calls[0].files[0].counts(), (1, 1));
    assert_eq!(calls[1].output.as_deref(), Some("built"));
    assert!(cx.debug_bounds("tool-detail").is_none());
    // Two calls in a row are one line until it is opened.
    assert!(cx.debug_bounds("tool-1").is_none());
    click_selector("run-1", cx);
    for row in ["tool-1", "tool-2"] {
        click_selector(row, cx);
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        assert!(cx.debug_bounds("tool-detail").is_some(), "{row}");
        click_selector(row, cx);
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        assert!(cx.debug_bounds("tool-detail").is_none(), "{row}");
    }
}

#[gpui_kit::test]
fn the_chat_is_searched_from_the_latest_message(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-find", TOOLS, "cat", cx);
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    cx.simulate_input("M");
    cx.run_until_parked();
    let found = |cx: &mut VisualTestContext| cx.read_entity(&view, Workbench::found_in_chat);
    // "mend it" and "Bash make".
    assert_eq!(found(cx), Some((2, 1, 2)));
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("found-2").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(found(cx), Some((0, 0, 2)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(found(cx), Some((2, 1, 2)));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(found(cx), None);
    cx.simulate_input("back in the field");
    assert_eq!(super::chat_typed(&view, cx), "back in the field");
}

#[gpui_kit::test]
fn a_turn_that_is_over_folds_its_details_until_they_are_asked_for(cx: &mut TestAppContext) {
    let record = |kind: &str, second: u8, content: serde_json::Value| {
        let record = serde_json::json!({
            "type": kind,
            "timestamp": format!("2026-01-01T00:00:{second:02}.000Z"),
            "message": { "role": kind, "content": content },
        });
        format!("{record}\n")
    };
    let said = [
        record("user", 0, "mend it".into()),
        record(
            "assistant",
            1,
            serde_json::json!([
                { "type": "text", "text": "Let me look" },
                { "type": "tool_use", "id": "t", "name": "Bash", "input": { "command": "make" } },
            ]),
        ),
        record(
            "assistant",
            5,
            serde_json::json!([{ "type": "text", "text": "Mended" }]),
        ),
    ]
    .concat();
    let (_place, view, cx) = chat("chat-turn-details", &said, "cat", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let rows =
        |cx: &mut VisualTestContext| cx.read_entity(&view, |workbench, _| workbench.chat_folded());
    assert_eq!(rows(cx), 2);
    click_selector("turn-details-0", cx);
    cx.run_until_parked();
    assert_eq!(rows(cx), 0);
    click_selector("turn-details-0", cx);
    cx.run_until_parked();
    assert_eq!(rows(cx), 2);
    // What the search finds is shown.
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    cx.simulate_input("look");
    cx.run_until_parked();
    assert_eq!(rows(cx), 0);
}

#[gpui_kit::test]
fn a_turn_that_waits_for_an_answer_is_not_summed_up_as_over(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"user","message":{"content":"mend it"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"a.rs","old_string":"old","new_string":"new"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        "\n",
    );
    let waits = "echo waiting > \"$ORCXIDE_STATUS\"\necho asking\ncat";
    let (_place, view, cx) = chat("chat-turn-waits", said, waits, cx);
    wait_for(&view, "asking", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("turn-changes-1").is_none());
    assert!(cx.debug_bounds("turn-changes-2").is_none());
    assert!(cx.debug_bounds("turn-changes-3").is_none());
}

/// Claude Code that is at work until `done` appears, and keeps what it is sent.
const BUSY: &str = "echo working > \"$ORCXIDE_STATUS\"\nstty -icanon -echo\nprintf '\\033[?2004h'\necho taking\n(while [ ! -e \"$0.done\" ]; do sleep 0.05; done; echo done > \"$ORCXIDE_STATUS\") &\ncat > \"$0.got\"";

#[gpui_kit::test]
fn what_is_written_while_the_agent_works_waits_for_its_turn_to_end(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-queue", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    let got = place.root.join("bin/claude.got");
    let sent = || std::fs::read_to_string(&got).unwrap_or_default();
    for text in ["first", "second", "third"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }
    assert_eq!(super::chat_typed(&view, cx), "");
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-2").is_some());
    // The menu of the chat opens over the queue too.
    right_press("queued-0", cx);
    assert!(cx.debug_bounds("chat-menu-Copy Context").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    // Taken back into the field, and thrown away.
    click_selector("queued-edit-2", cx);
    cx.run_until_parked();
    assert_eq!(super::chat_typed(&view, cx), "third");
    cx.refresh().expect("drawn");
    click_selector("queued-delete-1", cx);
    cx.run_until_parked();
    let pass = |cx: &mut VisualTestContext| {
        for _ in 0..20 {
            cx.executor().advance_clock(Duration::from_millis(500));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    pass(cx);
    assert_eq!(sent(), "", "sent while the agent worked");

    std::fs::write(place.root.join("bin/claude.done"), "").expect("write");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !sent().contains("first") {
        assert!(Instant::now() < deadline, "not sent");
        pass(cx);
    }
    assert!(
        !sent().contains("second") && !sent().contains("third"),
        "{}",
        sent()
    );
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_none());
}

#[gpui_kit::test]
fn messages_are_copied_and_earlier_ones_are_loaded(cx: &mut TestAppContext) {
    let mut said = String::new();
    for at in 0..450 {
        let _ = writeln!(
            said,
            "{{\"type\":\"user\",\"timestamp\":\"2026-01-02T03:04:05.000Z\",\"message\":{{\"content\":\"m{at}\"}}}}"
        );
    }
    // A picture of one pixel, and the record that names where another is kept.
    said.push_str(concat!(
        r#"{"type":"user","message":{"content":[{"type":"text","text":"[Image #1] look"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="}}]}}"#,
        "\n",
        r#"{"type":"user","isMeta":true,"message":{"content":[{"type":"text","text":"[Image: source: /nowhere.png]"}]}}"#,
        "\n",
    ));
    let (_place, view, cx) = chat("chat-earlier", &said, "cat", cx);
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let messages = &workbench.chat.as_ref().expect("chat").messages;
            let last = messages.last().expect("one");
            assert_eq!((last.text.as_str(), last.pictures.len()), ("look", 1));
            (messages.len(), messages[0].text.clone(), messages[0].at)
        })
    };
    assert_eq!(shown(cx), (300, "m151".to_owned(), Some(1_767_323_045)));
    assert!(cx.debug_bounds("chat-picture").is_some());
    click_selector("load-earlier", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert_eq!(shown(cx).0, 451);
    assert_eq!(shown(cx).1, "m0");
    assert!(cx.debug_bounds("load-earlier").is_none());
    // What was at the top stays there, and shows its time and its button under the pointer.
    let row = cx.debug_bounds("said-151").expect("shown").center();
    cx.simulate_mouse_move(row, None, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("time-151").is_some());
    click_selector("copy-151", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("m151"));
}

/// Press `keys` in the field and give the writes to the terminal their time.
fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn pass(cx: &VisualTestContext) {
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn set(view: &Entity<Workbench>, cx: &mut VisualTestContext, chat: impl FnOnce(&mut ChatConfig)) {
    view.update(cx, |workbench, cx| {
        chat(&mut workbench.prefs.chat);
        cx.notify();
    });
}

#[gpui_kit::test]
fn the_send_key_and_the_queueing_of_follow_ups_are_those_that_are_chosen(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-keys", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    let got = place.root.join("bin/claude.got");
    let sent = || std::fs::read_to_string(&got).unwrap_or_default();
    // With Ctrl+Enter, Enter makes a line.
    set(&view, cx, |c| c.send_shortcut = SendShortcut::ModEnter);
    cx.simulate_input("one");
    press(cx, "enter");
    cx.simulate_input("two");
    assert_eq!(super::chat_typed(&view, cx), "one\ntwo");
    press(cx, "ctrl-enter");
    assert_eq!(super::chat_typed(&view, cx), "");
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_some());
    // With nothing written, the other way of sending takes what waits first.
    press(cx, "ctrl-alt-enter");
    pass(cx);
    assert!(sent().contains("two"), "{}", sent());
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_none());

    set(&view, cx, |c| c.send_shortcut = SendShortcut::ShiftEnter);
    cx.simulate_input("three");
    press(cx, "enter");
    assert_eq!(super::chat_typed(&view, cx), "three\n");
    press(cx, "shift-enter");
    assert_eq!(super::chat_typed(&view, cx), "");
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_some());

    // Without queueing, a follow-up goes at once, and the other way of sending keeps it.
    set(&view, cx, |c| {
        c.send_shortcut = SendShortcut::Enter;
        c.queue_follow_ups = false;
    });
    cx.simulate_input("four");
    press(cx, "enter");
    pass(cx);
    assert!(sent().contains("four"), "{}", sent());
    cx.simulate_input("five");
    press(cx, "ctrl-enter");
    pass(cx);
    assert!(!sent().contains("five"), "{}", sent());
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-1").is_some());
}

#[gpui_kit::test]
fn a_waiting_message_is_moved_by_its_grip(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-reorder", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    for text in ["one", "two", "three"] {
        cx.simulate_input(text);
        press(cx, "enter");
    }
    cx.refresh().expect("drawn");
    let order = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let chat = workbench.chat.as_ref().expect("a chat");
            workbench.sidebar.queued[&chat.pane].messages.join(" ")
        })
    };
    assert_eq!(order(cx), "one two three");

    // Taken hold of, it goes where the arrows say, and on from there.
    click_selector("queued-grip-2", cx);
    press(cx, "up");
    assert_eq!(order(cx), "one three two");
    cx.refresh().expect("drawn");
    press(cx, "up");
    assert_eq!(order(cx), "three one two");
    cx.refresh().expect("drawn");
    press(cx, "up down");
    assert_eq!(order(cx), "one three two");

    // Dragged onto another, it takes that place.
    cx.refresh().expect("drawn");
    let from = cx.debug_bounds("queued-grip-0").expect("shown").center();
    let to = cx.debug_bounds("queued-2").expect("shown").center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(order(cx), "three two one");
}

#[gpui_kit::test]
fn the_chat_is_as_wide_as_the_settings_say(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-width", TOOLS, "cat", cx);
    cx.simulate_resize(size(px(2000.), px(900.)));
    let width = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.debug_bounds("chat-column").expect("shown").size.width
    };
    let comfortable = width(cx);
    set(&view, cx, |c| c.width = ChatWidth::Wide);
    let wide = width(cx);
    set(&view, cx, |c| c.width = ChatWidth::Full);
    let full = width(cx);
    assert!(
        comfortable < wide && wide < full,
        "{comfortable:?} {wide:?} {full:?}"
    );
}

/// Claude Code that waits for text and keeps what it is sent.
const IDLE: &str = "echo done > \"$ORCXIDE_STATUS\"\nstty -icanon -echo\nprintf '\\033[?2004h'\necho taking\ncat > \"$0.got\"";

#[gpui_kit::test]
fn a_turn_that_a_limit_ended_is_continued_once_the_limit_resets(cx: &mut TestAppContext) {
    let limit = r#"{"type":"assistant","timestamp":"t1","isApiErrorMessage":true,"error":"rate_limit","message":{"content":[{"type":"text","text":"You've hit your session limit · resets 3pm"}]}}"#;
    let (place, view, cx) = chat("chat-limit", &format!("{limit}\n"), IDLE, cx);
    wait_for(&view, "taking", cx);
    let got = place.root.join("bin/claude.got");
    let sent = || std::fs::read_to_string(&got).unwrap_or_default();
    pass(cx);
    // The reset is not known yet: nothing is sent.
    assert_eq!(sent(), "");
    let reset = |view: &Entity<Workbench>, cx: &mut VisualTestContext, at: u64| {
        view.update(cx, |workbench, cx| {
            let watched = workbench.care.limits.values_mut().next().expect("watched");
            watched.at = Some(at);
            cx.notify();
        });
    };
    let now = crate::workbench::rates::now();
    reset(&view, cx, now + 3600);
    pass(cx);
    cx.refresh().expect("drawn");
    // The card says when it goes on, and offers not to.
    assert!(cx.debug_bounds("limit-card").is_some());
    assert!(cx.debug_bounds("limit-auto").is_some());
    assert_eq!(sent(), "");
    // Turned off, it is left to the user also after the reset.
    set(&view, cx, |c| c.resume_after_limit = false);
    reset(&view, cx, now - 120);
    pass(cx);
    assert_eq!(sent(), "");
    set(&view, cx, |c| c.resume_after_limit = true);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !sent().contains("Continue where you left off.") {
        assert!(Instant::now() < deadline, "not sent: {}", sent());
        pass(cx);
    }
    pass(cx);
    assert_eq!(sent().matches("Continue where").count(), 1, "{}", sent());
}

#[gpui_kit::test]
fn the_cache_of_an_idle_claude_is_counted_down_on_its_workspace(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-cache", TOOLS, IDLE, cx);
    wait_for(&view, "taking", cx);
    pass(cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("cache-timer").is_none());
    set(&view, cx, |c| c.cache_timer = true);
    pass(cx);
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.care.idle.len(), 1);
    });
}

#[gpui_kit::test]
fn the_reasoning_is_folded_and_events_are_lines(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Weigh it"}]}}"#,
        "\n",
        r#"{"type":"system","subtype":"compact_boundary"}"#,
        "\n",
    );
    let (_place, _view, cx) = chat("chat-asides", said, "cat", cx);
    assert!(cx.debug_bounds("aside-1").is_some());
    assert!(cx.debug_bounds("reasoning-text").is_none());
    click_selector("aside-0", cx);
    assert!(cx.debug_bounds("reasoning-text").is_some());
    click_selector("aside-0", cx);
    assert!(cx.debug_bounds("reasoning-text").is_none());
}

#[gpui_kit::test]
fn a_turn_ends_with_what_it_changed(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"user","message":{"content":"mend it"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"a.rs","old_string":"old","new_string":"new"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":"thanks"}}"#,
        "\n",
    );
    let (_place, _view, cx) = chat("chat-turn", said, "cat", cx);
    // Before what was said next, and not after it, as that turn changed nothing.
    assert!(cx.debug_bounds("turn-changes-2").is_some());
    assert!(cx.debug_bounds("turn-changes-3").is_none());
    assert!(cx.debug_bounds("turn-diff").is_none());
    click_selector("changed-2-0", cx);
    assert!(cx.debug_bounds("turn-diff").is_some());
}

#[gpui_kit::test]
fn a_turn_names_the_pull_request_it_opened(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"user","message":{"content":"ship it"}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"gh pr create --fill"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"https://github.com/o/r/pull/7\n"}]}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"done"}]}}"#,
        "\n",
    );
    let (_place, view, cx) = chat("chat-opened", said, "cat", cx);
    assert!(cx.debug_bounds("opened-pull-3-0").is_some());
    set(&view, cx, |c| c.opened_pull_requests = false);
    assert!(cx.debug_bounds("opened-pull-3-0").is_none());
}

#[gpui_kit::test]
fn the_task_list_is_shown_where_it_changed_and_above_the_field(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"TodoWrite","input":{"todos":[{"content":"a","status":"pending"}]}}]}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"on it"}]}}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"TodoWrite","input":{"todos":[{"content":"a","status":"in_progress"}]}},{"type":"tool_use","id":"t3","name":"Bash","input":{"command":"serve","run_in_background":true}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","content":"Command running in background with ID: b1."}]}}"#,
        "\n",
    );
    let (_place, _view, cx) = chat("chat-plan", said, "cat", cx);
    assert!(cx.debug_bounds("plan-0").is_some() && cx.debug_bounds("plan-2").is_some());
    assert!(cx.debug_bounds("whole-plan").is_none());
    click_selector("full-list-2", cx);
    assert!(cx.debug_bounds("whole-plan").is_some());
    assert!(cx.debug_bounds("docked-list").is_none());
    click_selector("docked-tasks", cx);
    assert!(cx.debug_bounds("docked-list").is_some());
    assert!(cx.debug_bounds("docked-background").is_some());
}

#[gpui_kit::test]
fn a_usage_limit_is_a_card_and_the_context_a_ring(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","message":{"model":"m","content":"ok","usage":{"input_tokens":100000}}}"#,
        "\n",
        r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-03-02T09:00:00Z","message":{"content":[{"type":"text","text":"You've hit your session limit · resets 3pm (UTC)"}]}}"#,
        "\n",
    );
    let script = "read -r said; printf '%s' \"$said\" > \"${ORCXIDE_STATUS%.*}.heard\"; cat";
    let (place, _view, cx) = chat("chat-limit-card", said, script, cx);
    assert!(cx.debug_bounds("context-ring").is_some());
    assert!(cx.debug_bounds("limit-card").is_some());
    // Its reset has passed: nothing is sent until the user says so.
    assert!(cx.debug_bounds("limit-auto").is_none());
    let heard = || {
        let files = std::fs::read_dir(place.root.join("status"))
            .into_iter()
            .flatten()
            .flatten();
        files
            .map(|file| file.path())
            .find(|path| path.extension().is_some_and(|e| e == "heard"))
            .and_then(|path| std::fs::read_to_string(path).ok())
    };
    assert_eq!(heard(), None);
    click_selector("limit-continue", cx);
    let started = Instant::now();
    while heard().is_none_or(|text| !text.contains("Continue where you left off")) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "heard {:?}",
            heard()
        );
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
fn a_sub_agent_opens_to_what_it_does(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Agent","input":{"description":"Survey"}}]}}"#,
        "\n",
    );
    // The sub-agent writes beside the conversation, which itself does not change.
    let script = concat!(
        "d=\"$(dirname \"$ORCXIDE_STATUS\")/../claude/projects/p/s-9/subagents\"\n",
        "mkdir -p \"$d\"\n",
        "printf '%s' '{\"toolUseId\":\"t1\",\"agentType\":\"Explore\",\"description\":\"Survey\"}' > \"$d/agent-a.meta.json\"\n",
        "printf '%s\\n' '{\"type\":\"user\",\"isSidechain\":true,\"message\":{\"content\":\"Look around\"}}' '{\"type\":\"assistant\",\"isSidechain\":true,\"message\":{\"content\":\"Looking\"}}' > \"$d/agent-a.jsonl\"\n",
        "cat",
    );
    let (_place, view, cx) = chat("chat-agents", said, script, cx);
    let started = Instant::now();
    let found = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let chat = workbench.chat.as_ref().expect("chat");
            let call = chat.messages.first().and_then(|m| m.call.as_ref());
            call.is_some_and(|c| c.subagent.is_some())
        })
    };
    while !found(cx) {
        assert!(started.elapsed() < Duration::from_secs(10), "no sub-agent");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("agents-working").is_some());
    assert!(cx.debug_bounds("subagent-steps").is_none());
    // Its row opens to what it does, with the way into its own chat.
    click_selector("subagent-0", cx);
    assert!(cx.debug_bounds("subagent-details").is_some());
    click_selector("subagent-open-0", cx);
    assert!(cx.debug_bounds("subagent-steps").is_some());
    assert!(cx.debug_bounds("subagent-read-only").is_some());
    // The message box is not there, and Escape goes back to it.
    assert!(cx.debug_bounds("send-message").is_none());
    // It can be stopped once the client has named its task.
    assert!(cx.debug_bounds("subagent-stop").is_none());
    cx.update_entity(&view, |workbench, cx| {
        let chat = workbench.chat.as_mut().expect("chat");
        chat.sheet.told(vec![("t1".to_owned(), "a".to_owned())]);
        cx.notify();
    });
    cx.refresh().expect("drawn");
    click_selector("subagent-stop", cx);
    cx.read_entity(&view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("chat");
        assert!(chat.sheet.stops("t1"));
    });
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds("subagent-sheet").is_none());
    assert!(cx.debug_bounds("send-message").is_some());
}

/// Its badge stands where the mark of a terminal did, and a name of the conversation heads it.
fn the_heading_has_the_badge_and_the_name_of_the_conversation(
    pane: crate::layout::Id,
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
) {
    let logo = Box::leak(format!("pane-logo-{pane}: claude").into_boxed_str());
    assert!(cx.debug_bounds(logo).is_some());
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            let held = workbench.panes.get_mut(&pane).expect("pane");
            held.conversation = Some("Fix the login".to_owned());
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let named = Box::leak(format!("pane-title-{pane}: Fix the login").into_boxed_str());
    assert!(cx.debug_bounds(named).is_some());
}

#[gpui_kit::test]
fn a_model_and_a_mode_are_switched_with_the_commands_of_the_agent(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","message":{"model":"claude-opus-4-8","content":"ok"}}"#,
        "\n",
    );
    let script = concat!(
        "stty raw -echo\n",
        "printf '\\033[?2004haccept edits on'\n",
        "cat > \"${ORCXIDE_STATUS%.*}.heard\"",
    );
    let (place, view, cx) = chat("chat-options", said, script, cx);
    let started = Instant::now();
    let idle = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            let pane = workbench.chat.as_ref().expect("chat").pane;
            workbench.agent_reads(pane, Some("claude"), cx)
        })
    };
    while !idle(cx) {
        assert!(started.elapsed() < Duration::from_secs(10), "no prompt");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.refresh().expect("drawn");
    for shown in [
        "option-model",
        "option-effort",
        "option-fast",
        "option-permissions",
    ] {
        assert!(cx.debug_bounds(shown).is_some(), "{shown}");
    }
    let heard = || {
        let files = std::fs::read_dir(place.root.join("status"))
            .into_iter()
            .flatten()
            .flatten();
        files
            .map(|file| file.path())
            .find(|path| path.extension().is_some_and(|e| e == "heard"))
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default()
    };
    // The list of models is searched by typing, and Enter picks the first of what is left.
    click_selector("option-model", cx);
    cx.refresh().expect("drawn");
    cx.simulate_input("haiku");
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("model-row-0").is_none(), "filtered out");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("option-permissions", cx);
    // Nothing says which effort it has, so the first step up is the lowest level.
    cx.simulate_keystrokes("shift-up");
    cx.simulate_keystrokes("shift-up");
    let started = Instant::now();
    while !(heard().contains("/model haiku")
        && heard().contains("\x1b[Z")
        && heard().contains("/effort low")
        && heard().contains("/effort medium"))
    {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "heard {:?}",
            heard()
        );
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }

    // The line over the pane of an agent names it, not the terminal.
    let pane = cx.read_entity(&view, |workbench, _| {
        workbench.chat.as_ref().expect("chat").pane
    });
    cx.refresh().expect("drawn");
    let named = Box::leak(format!("pane-title-{pane}: Claude").into_boxed_str());
    assert!(cx.debug_bounds(named).is_some());
    the_heading_has_the_badge_and_the_name_of_the_conversation(pane, &view, cx);

    // While it works, an agent in a terminal takes no command; a structured chat takes its effort.
    let file = cx.read_entity(&view, |workbench, _| {
        workbench.chat.as_ref().expect("chat").status_file.clone()
    });
    std::fs::write(&file, "working").expect("status");
    let stepped = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |workbench, cx| workbench.step_effort(true, cx)))
    };
    assert!(!stepped(cx));
    std::fs::write(crate::structured::marker(&file), "").expect("marker");
    assert!(stepped(cx));
    let started = Instant::now();
    while !heard().contains("/effort high") {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "heard {:?}",
            heard()
        );
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
fn a_rewind_asks_first_and_leaves_the_conversation_as_it_was(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"user","uuid":"1","sessionId":"s-9","message":{"content":"one"}}"#,
        "\n",
        r#"{"type":"assistant","uuid":"2","sessionId":"s-9","message":{"content":"first"}}"#,
        "\n",
        r#"{"type":"user","uuid":"3","sessionId":"s-9","message":{"content":"two"}}"#,
        "\n",
        r#"{"type":"assistant","uuid":"4","sessionId":"s-9","message":{"content":"second"}}"#,
        "\n",
    );
    let (place, view, cx) = chat("chat-rewind", said, "cat", cx);
    // Nothing comes before the first words, and each answer can be forked from.
    assert!(cx.debug_bounds("rewind-0").is_none());
    assert!(cx.debug_bounds("fork-1").is_some() && cx.debug_bounds("fork-3").is_some());
    let conversations = || {
        let directory = place.root.join("claude/projects/p");
        let files = std::fs::read_dir(directory).expect("sessions").flatten();
        let mut names: Vec<_> = files
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
            .collect();
        names.sort();
        names
    };
    let before = conversations();
    assert_eq!(before.len(), 1);
    click_selector("rewind-2", cx);
    let asked = cx.read_entity(&view, |workbench, _| {
        let confirmation = workbench.confirmation.as_ref().expect("asked");
        format!("{:?}", confirmation.lines)
    });
    assert!(
        asked.contains("2 messages leave the conversation."),
        "{asked}"
    );
    let asked = cx.read_entity(&view, |workbench, _| {
        let confirmation = workbench.confirmation.as_ref().expect("asked");
        format!("{:?}", confirmation.lines)
    });
    // The messages have no time, so no snapshot is theirs.
    assert!(
        asked.contains("No file snapshot was saved for this message."),
        "{asked}"
    );
    assert!(cx.debug_bounds("rewind-files").is_none());
    assert_eq!(conversations(), before);
    click_selector("rewind-confirm", cx);
    cx.run_until_parked();
    let after = conversations();
    assert_eq!(after.len(), 2);
    let made = after
        .iter()
        .find(|path| !before.contains(path))
        .expect("made");
    let made = std::fs::read_to_string(made).expect("written");
    assert!(made.contains("first") && !made.contains("two"), "{made}");
    assert_eq!(std::fs::read_to_string(&before[0]).expect("kept"), said);
}

#[gpui_kit::test]
fn a_rewind_puts_the_files_back_after_saying_which_are_lost(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"user","uuid":"1","sessionId":"s-9","message":{"content":"one"}}"#,
        "\n",
        r#"{"type":"assistant","uuid":"2","sessionId":"s-9","message":{"content":"first"}}"#,
        "\n",
    );
    let repository = std::env::temp_dir().join(format!("orcxide-rewound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repository);
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "--quiet"]);
    std::fs::write(repository.join("kept"), "before\n").expect("write");
    let started = (workbench as Window, Some(repository.clone()));
    let (place, view, cx) = chat_in("chat-rewind-files", said, "cat", started, cx);
    cx.simulate_input("write it");
    cx.simulate_keystrokes("enter");
    // The snapshot is taken aside before the words are typed.
    wait_for(&view, "write it^[[201~", cx);
    std::fs::write(repository.join("kept"), "after\n").expect("write");
    std::fs::write(repository.join("made"), "new\n").expect("write");
    let now = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%S.000Z"])
        .output()
        .expect("date");
    let now = String::from_utf8_lossy(&now.stdout).trim().to_owned();
    let asked = format!(
        r#"{{"type":"user","uuid":"3","sessionId":"s-9","timestamp":"{now}","message":{{"content":"write it"}}}}"#,
    );
    let transcript = place.root.join("claude/projects/p/s-9.jsonl");
    std::fs::write(&transcript, format!("{said}{asked}\n")).expect("write");
    let shown = |selector: &'static str, cx: &mut VisualTestContext| {
        for _ in 0..500 {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.refresh().expect("drawn");
            if cx.debug_bounds(selector).is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{selector} is not shown");
    };
    shown("rewind-2", cx);
    click_selector("rewind-2", cx);
    shown("rewind-files", cx);
    let lines = cx.read_entity(&view, |workbench, _| {
        let confirmation = workbench.confirmation.as_ref().expect("asked");
        format!("{:?}", confirmation.lines)
    });
    assert!(lines.contains("Files that are deleted: 1"), "{lines}");
    assert!(lines.contains("\"made\""), "{lines}");
    assert!(lines.contains("Files whose changes are lost: 1"), "{lines}");
    // Asking changes nothing.
    assert!(repository.join("made").exists());
    click_selector("rewind-files", cx);
    for _ in 0..500 {
        cx.run_until_parked();
        if !repository.join("made").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!repository.join("made").exists());
    let kept = std::fs::read_to_string(repository.join("kept")).expect("read");
    assert_eq!(kept, "before\n");
    let _ = std::fs::remove_dir_all(&repository);
}

#[gpui_kit::test]
fn a_bot_is_named_from_the_field_of_a_chat(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-bot-mention", TOOLS, "cat", cx);
    let bots = orcxide_core::Bots::new(place.root.join("bots"));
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
    bots.create("Scout Two", settings).expect("made");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.bots.store = Some(bots.clone());
            workbench.read_bots();
            cx.notify();
        });
    });
    cx.simulate_input("ask @Sco");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    // The name as it is, without quotes: the whole of it is looked for after the `@`.
    assert_eq!(super::chat_typed(&view, cx), "ask @Scout Two ");
}

#[gpui_kit::test]
fn a_chat_of_a_bot_is_picked_under_its_name(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-mention-chats", TOOLS, "cat", cx);
    let bots = orcxide_core::Bots::new(place.root.join("bots"));
    bots.create("Scout", super::claude_bot()).expect("made");
    let home = bots.list().remove(0).home;
    for (id, words) in [("c-1", "fix the build"), ("c-2", "write notes")] {
        let said = format!(
            r#"{{"type":"user","cwd":"{}","message":{{"content":"{words}"}}}}"#,
            home.display()
        );
        let file = place.root.join(format!("claude/projects/p/{id}.jsonl"));
        std::fs::write(file, said + "\n").expect("session");
    }
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.bots.store = Some(bots.clone());
            workbench.read_bots();
            cx.notify();
        });
    });
    let offered = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref().expect("chat");
            let offers = chat.composer.offered.iter();
            offers.map(|offer| offer.insert.clone()).collect::<Vec<_>>()
        })
    };
    cx.simulate_input("ask @Sco");
    assert_eq!(offered(cx).first().map(String::as_str), Some("@Scout"));
    cx.simulate_keystrokes("right");
    assert_eq!(offered(cx).len(), 2);
    // Backspace with nothing typed to filter goes back to the bots, and the text stays.
    cx.simulate_keystrokes("backspace");
    assert_eq!(offered(cx).first().map(String::as_str), Some("@Scout"));
    assert_eq!(super::chat_typed(&view, cx), "ask @Sco");
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    // The filter takes spaces; with nothing left, Enter sends nothing.
    cx.simulate_input("nothing such");
    assert_eq!(offered(cx), Vec::<String>::new());
    cx.simulate_keystrokes("enter");
    assert_eq!(super::chat_typed(&view, cx), "ask @Sconothing such");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    for _ in 0.."nothing such".len() {
        cx.simulate_keystrokes("backspace");
    }
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    cx.simulate_input("fix build");
    assert_eq!(offered(cx), ["[Bot: Scout](bot-chat:scout/c-1)"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        super::chat_typed(&view, cx),
        "ask [Bot: Scout](bot-chat:scout/c-1) "
    );
}

#[gpui_kit::test]
fn hidden_characters_are_taken_out_of_what_is_pasted_and_it_is_said(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-hidden", TOOLS, "cat", cx);
    cx.simulate_input("run ");
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
        "the\u{e0041}\u{200b} tests".to_owned(),
    ));
    press(cx, "ctrl-v");
    assert_eq!(super::chat_typed(&view, cx), "run the tests");
    assert!(cx.debug_bounds("hidden-characters").is_some());
    // The cursor stands after what was pasted.
    cx.simulate_input(" now");
    assert_eq!(super::chat_typed(&view, cx), "run the tests now");
    super::click_selector("dismiss-hidden-characters", cx);
    assert!(cx.debug_bounds("hidden-characters").is_none());
}

/// A conversation that is higher than the window.
fn long_talk(turns: usize) -> String {
    let mut said = String::new();
    for turn in 0..turns {
        let _ = writeln!(
            said,
            r#"{{"type":"user","message":{{"content":"prompt {turn}"}}}}"#
        );
        let _ = writeln!(
            said,
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"answer {turn}"}}]}}}}"#
        );
    }
    said
}

fn drawn(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    cx.run_until_parked();
}

fn below(view: &Entity<Workbench>, cx: &VisualTestContext) -> f32 {
    cx.read_entity(view, |workbench, _| {
        f32::from(workbench.chat_below().expect("chat"))
    })
}

fn wheel(by: f32, cx: &mut VisualTestContext) {
    let position = cx.debug_bounds("chat").expect("chat").center();
    cx.simulate_event(gpui_kit::ScrollEvent {
        position,
        delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(by))),
        ..Default::default()
    });
    drawn(cx);
}

/// Append to the session and wait until the chat holds `count` messages.
fn goes_on(root: &std::path::Path, view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    let file = root.join("claude/projects/p/s-9.jsonl");
    let held = |cx: &VisualTestContext| {
        cx.read_entity(view, |workbench, _| {
            workbench.chat.as_ref().expect("chat").messages.len()
        })
    };
    let before = held(cx);
    let mut said = std::fs::read_to_string(&file).expect("read");
    said.push_str(
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one more\"}]}}\n",
    );
    std::fs::write(&file, said).expect("write");
    let deadline = Instant::now() + Duration::from_secs(10);
    while held(cx) == before {
        assert!(Instant::now() < deadline, "not read again");
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.read_chat(window, cx));
        });
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    drawn(cx);
}

#[gpui_kit::test]
fn a_reader_of_older_messages_keeps_their_place(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-place", &long_talk(60), "cat", cx);
    drawn(cx);
    assert!(below(&view, cx) < 1.);
    assert!(cx.debug_bounds("jump-latest").is_none());

    wheel(600., cx);
    let left = below(&view, cx);
    assert!(left > 500., "{left}");
    assert!(cx.debug_bounds("jump-latest").is_some());
    goes_on(&place.root, &view, cx);
    assert!(below(&view, cx) > left, "the view was moved to the end");

    click_selector("jump-latest", cx);
    drawn(cx);
    assert!(below(&view, cx) < 1.);
    assert!(cx.debug_bounds("jump-latest").is_none());
    // The end is followed again.
    goes_on(&place.root, &view, cx);
    assert!(below(&view, cx) < 1.);

    // So is it when the reader scrolls back down by themself.
    wheel(600., cx);
    wheel(-2000., cx);
    goes_on(&place.root, &view, cx);
    assert!(below(&view, cx) < 1.);
}

#[gpui_kit::test]
fn the_rail_goes_back_to_what_was_asked(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-rail", &long_talk(60), "cat", cx);
    cx.simulate_resize(size(px(900.), px(600.)));
    drawn(cx);
    // Sampled to what fits, with both ends.
    assert!(cx.debug_bounds("rail-tick-0").is_some());
    assert!(cx.debug_bounds("rail-tick-59").is_some());
    click_selector("rail-tick-0", cx);
    drawn(cx);
    let left = below(&view, cx);
    assert!(left > 500., "{left}");
    assert!(cx.debug_bounds("jump-latest").is_some());

    cx.simulate_keystrokes("alt-down");
    drawn(cx);
    assert!(cx.debug_bounds("prompt-search").is_some());
    cx.simulate_input("prompt 3");
    drawn(cx);
    // "prompt 3" and "prompt 30" to "prompt 39", the latest chosen.
    assert!(cx.debug_bounds("prompt-result-10").is_some());
    assert!(cx.debug_bounds("prompt-result-11").is_none());
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    drawn(cx);
    assert!(cx.debug_bounds("prompt-search").is_none());
    let top = cx.read_entity(&view, |workbench, _| workbench.chat_top_message());
    assert_eq!(top.as_deref(), Some("prompt 3"));

    // A narrow chat has no room for it.
    cx.simulate_resize(size(px(500.), px(600.)));
    // The first frame measures the room, which the next one draws for. A refresh is drawn by the update after it.
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("prompt-rail").is_none());
}

#[gpui_kit::test]
fn a_reply_quotes_what_it_answers(cx: &mut TestAppContext) {
    // Keeps what it is sent.
    let keeps = "stty -icanon -echo\necho taking\ncat > \"$0.got\"";
    let (place, view, cx) = chat("chat-reply", &long_talk(1), keeps, cx);
    wait_for(&view, "taking", cx);
    drawn(cx);
    // The buttons of a message show under the pointer.
    let answer = |cx: &mut VisualTestContext| {
        let row = cx.debug_bounds("said-1").expect("shown").center();
        cx.simulate_mouse_move(row, None, gpui_kit::Modifiers::default());
        drawn(cx);
        cx.update(|_, _| {});
        click_selector("reply-1", cx);
    };
    // Given up with its button, and with Escape.
    answer(cx);
    drawn(cx);
    assert!(cx.debug_bounds("reply-strip").is_some());
    click_selector("cancel-reply", cx);
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("reply-strip").is_none());
    answer(cx);
    drawn(cx);
    cx.simulate_keystrokes("escape");
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("reply-strip").is_none());
    answer(cx);
    drawn(cx);
    cx.simulate_input("and then?");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let got = place.root.join("bin/claude.got");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let sent = std::fs::read_to_string(&got).unwrap_or_default();
        if sent.contains("> Replying to the earlier message from Claude")
            && sent.contains("> answer 0")
            && sent.contains("and then?")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "sent: {sent}");
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("reply-strip").is_none());
}

#[gpui_kit::test]
fn the_commands_of_the_project_are_offered(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-commands", TOOLS, "cat", cx);
    let claude = place.root.join("claude");
    std::fs::create_dir_all(claude.join("commands/git")).expect("directory");
    std::fs::write(claude.join("commands/git/ship.md"), "Ship it\n").expect("command");
    cx.simulate_input("/git:sh");
    drawn(cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(super::chat_typed(&view, cx).trim_end(), "/git:ship");
}

#[gpui_kit::test]
fn a_file_that_is_named_is_a_link_to_it(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"see notes.txt:1"}]}}"#,
        "\n",
    );
    let (place, view, cx) = chat("chat-links", said, "cat", cx);
    std::fs::write(place.root.join("notes.txt"), "x").expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.chat_from(place.root.clone(), window, cx);
        });
    });
    drawn(cx);
    let linked = cx.read_entity(&view, |workbench, _| workbench.chat_linked(0));
    let file = place.root.join("notes.txt");
    assert_eq!(
        linked,
        Some(format!("see [notes.txt:1](file://{}#L1)", file.display()))
    );
}

#[gpui_kit::test]
fn a_picture_is_enlarged_and_gone_through(cx: &mut TestAppContext) {
    // Two pictures of one pixel.
    let pixel = r#"{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="}}"#;
    let said = format!("{{\"type\":\"user\",\"message\":{{\"content\":[{pixel},{pixel}]}}}}\n");
    let (_place, view, cx) = chat("chat-pictures", &said, "cat", cx);
    drawn(cx);
    click_selector("picture-0-0", cx);
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("enlarged-picture").is_some());
    let shown =
        |cx: &VisualTestContext| cx.read_entity(&view, |workbench, _| workbench.chat_enlarged());
    assert_eq!(shown(cx), Some((0, 0)));
    cx.simulate_keystrokes("right");
    assert_eq!(shown(cx), Some((0, 1)));
    // The ends are ends.
    cx.simulate_keystrokes("right");
    assert_eq!(shown(cx), Some((0, 1)));
    cx.simulate_keystrokes("left");
    assert_eq!(shown(cx), Some((0, 0)));
    // A click on the picture goes to twice its size, as it is fitted at its own, and one more back.
    let view_of = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.chat_picture_zoom())
    };
    drawn(cx);
    cx.update(|_, _| {});
    drawn(cx);
    assert_eq!(view_of(cx), None);
    click_selector("picture-canvas", cx);
    assert_eq!(view_of(cx), Some(2.0));
    drawn(cx);
    click_selector("picture-canvas", cx);
    assert_eq!(view_of(cx), None);
    drawn(cx);
    click_selector("picture-zoom-in", cx);
    assert_eq!(view_of(cx), Some(1.25));
    // The next picture starts fitted.
    cx.simulate_keystrokes("right");
    assert_eq!(view_of(cx), None);
    drawn(cx);
    // Beside the picture, a click closes.
    let canvas = cx.debug_bounds("picture-canvas").expect("canvas");
    cx.simulate_click(
        canvas.bottom_left() + point(px(5.), px(-5.)),
        Modifiers::default(),
    );
    assert_eq!(shown(cx), None);
    drawn(cx);
    click_selector("picture-0-0", cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(shown(cx), None);
}

#[gpui_kit::test]
fn failed_workers_say_why_and_are_cleared_from_the_dock(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-failed-workers", TOOLS, "cat", cx);
    let store = place.root.join("store");
    std::fs::create_dir_all(&store).expect("directory");
    let worker = serde_json::json!({"state": "failed", "agent": "codex"});
    let state = serde_json::json!({
        "dispatches": [
            {"id": "ctx_1", "task_id": "task_1", "status": "failed", "worker": worker},
            {"id": "ctx_2", "task_id": "task_2", "status": "failed", "worker": worker},
        ],
    });
    let file = store.join("orchestration-state.json");
    std::fs::write(&file, state.to_string()).expect("state");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.bots.automations = Some(crate::automations::Store::new(store.clone()));
            workbench.chat_has_failed_workers(cx);
        });
    });
    drawn(cx);
    click_selector("docked-workers", cx);
    drawn(cx);
    // Its terminal is closed: a press says why it failed.
    click_selector("docked-worker-0", cx);
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("worker-why-0").is_some());
    click_selector("workers-clear-failed", cx);
    drawn(cx);
    let written = std::fs::read_to_string(&file).expect("state");
    let written: serde_json::Value = serde_json::from_str(&written).expect("json");
    for at in 0..2 {
        assert_eq!(written["dispatches"][at]["worker"]["cleared"], true);
    }
}

#[gpui_kit::test]
fn a_worker_of_the_chat_is_allowed_from_it(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-workers", TOOLS, "cat", cx);
    let store = place.root.join("store");
    std::fs::create_dir_all(&store).expect("directory");
    let state = serde_json::json!({
        "dispatches": [{"id": "ctx_1", "task_id": "task_1", "status": "dispatched"}],
        "approvals": [{"id": "apr_1", "dispatch_id": "ctx_1", "title": "Bash", "detail": "make", "state": "open"}],
    });
    let file = store.join("orchestration-state.json");
    std::fs::write(&file, state.to_string()).expect("state");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.bots.automations = Some(crate::automations::Store::new(store.clone()));
            workbench.chat_has_worker(cx);
        });
    });
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("docked-worker-0").is_some());
    click_selector("worker-allow-0-0", cx);
    drawn(cx);
    cx.update(|_, _| {});
    assert!(cx.debug_bounds("worker-allow-0-0").is_none());
    let written = std::fs::read_to_string(&file).expect("state");
    let written: serde_json::Value = serde_json::from_str(&written).expect("json");
    let approval = &written["approvals"][0];
    assert_eq!(
        (&approval["state"], &approval["decision"], &approval["by"]),
        (&"closed".into(), &"allow".into(), &"person".into())
    );
}

#[gpui_kit::test]
fn a_reader_who_went_up_keeps_their_place_on_send_where_that_is_chosen(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-chat-send-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("created");
    let (view, cx) = workbench(cx);
    let files = crate::workbench::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            let off = Some(false.into());
            workbench.put_setting("chat.scroll_to_latest_on_send", off, window, cx);
            workbench.put_setting("chat.line_height", Some(2.0.into()), window, cx);
            workbench.put_setting("chat.match_terminal", Some(true.into()), window, cx);
        });
    });
    cx.read_entity(&view, |workbench, _| {
        assert!(!workbench.prefs.chat.scroll_to_latest_on_send);
        assert!(workbench.prefs.chat.match_terminal);
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_tab_keeps_its_chat_view_and_another_group_shows_a_chat_of_its_own(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-several", TOOLS, "cat", cx);
    let first = cx.read_entity(&view, |w, _| w.chat.as_ref().expect("a chat").pane);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    // The new tab is a terminal; the first one is still in chat view.
    assert!(cx.debug_bounds("chat").is_none());
    cx.simulate_keystrokes("ctrl-shift-j");
    let second = cx.read_entity(&view, |w, _| w.chat.as_ref().expect("a chat").pane);
    assert_ne!(first, second);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let item = Item::Terminal(workbench.tab().expect("a tab").id);
            let group = workbench.workspace().groups.focused_id();
            workbench.move_to_split(item, group, Side::Right, window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    cx.read_entity(&view, |workbench, _| {
        let mut shown = workbench.shown_chats();
        shown.sort_unstable();
        let mut both = vec![first, second];
        both.sort_unstable();
        assert_eq!(shown, both);
        // The one that was moved has the keys.
        assert_eq!(workbench.chat.as_ref().map(|chat| chat.pane), Some(second));
    });
    cx.simulate_input("for the second");
    assert_eq!(super::chat_typed(&view, cx), "for the second");
    // Back to the terminals of one tab leaves the other chat as it is.
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.shown_chats(), [first]);
    });
}

#[gpui_kit::test]
fn a_chat_covers_its_pane_and_leaves_the_terminal_beside_it(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-pane-cover", TOOLS, "cat", cx);
    let whole = cx.debug_bounds("chat").expect("the chat").size.width;
    cx.dispatch_action(crate::workbench::SplitRight);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let half = cx.debug_bounds("chat").expect("the chat").size.width;
    assert!(half < whole * 0.6, "{half:?} of {whole:?}");
    // The shortcut takes the tab out of chat view, whichever pane has the keys, and gives them to the agent.
    let agent = cx.read_entity(&view, |w, _| w.chat.as_ref().expect("a chat").pane);
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("chat").is_none());
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.tab().map(|tab| tab.active), Some(agent));
    });
    // Closing the pane of a chat ends the chat view.
    cx.simulate_keystrokes("ctrl-shift-j");
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.close_panes(&[agent], window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    // It does not move to the pane beside it.
    assert!(cx.debug_bounds("chat").is_none());
    assert!(cx.read_entity(&view, |workbench, _| workbench.chat.is_none()));
}

#[gpui_kit::test]
fn a_chat_view_is_kept_when_the_window_is_opened_again(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-chat-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _place = Place { root: root.clone() };
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(project.join("s-9.jsonl"), TOOLS).expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    crate::stand_in::write(
        root.join("bin/claude"),
        "#!/bin/sh\nprintf s-9 > \"${ORCXIDE_STATUS%.*}.session\"\nprintf '\\033[?2004h'\necho started\ncat\n",
    );
    let directory = orcxide_protocol::RuntimeDirectory::new(root.join("runtime"));
    let set_up = |workbench: &mut Workbench| {
        workbench.agent_path = Some(root.join("bin").into_os_string());
        workbench.status_directory = Some(root.join("status"));
        workbench.session_roots = Some(orcxide_core::Roots::under(&root));
    };
    let daemon = super::serve(&directory, &root);
    {
        let (view, cx) = super::connected_with(&directory, first, set_up);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let launch = workbench.launches().remove(0);
                workbench.start_agent(launch, window, cx);
            });
        });
        wait_for(&view, "started", cx);
        cx.simulate_keystrokes("ctrl-shift-j");
        cx.run_until_parked();
        // The daemon hears the window on a connection of its own.
        let client = crate::backend::Client::connect(&directory).expect("connect");
        super::until(cx, "saved", |_| {
            client
                .layout()
                .ok()
                .flatten()
                .is_some_and(|layout| layout.contains("\"chat\":"))
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }

    let (view, cx) = super::connected_with(&directory, second, set_up);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("chat").is_some());
    cx.read_entity(&view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("a chat");
        assert_eq!(Some(chat.pane), workbench.active_pane());
    });
    super::stop(&directory, daemon);
}

const BLOCK: &str = concat!(
    r#"{"type":"user","message":{"content":"how is it built"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"```sh\nmake all\n```"}]}}"#,
    "\n",
);

fn right_press(selector: &'static str, cx: &mut VisualTestContext) {
    cx.refresh().expect("drawn");
    let at = cx.debug_bounds(selector).expect("shown").center();
    right_press_at(at, cx);
}

fn right_press_at(at: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().expect("drawn");
}

fn choose_row(selector: &'static str, cx: &mut VisualTestContext) {
    click_selector(selector, cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
}

fn clipboard(cx: &VisualTestContext) -> String {
    let item = cx.read_from_clipboard();
    item.and_then(|item| item.text()).unwrap_or_default()
}

#[gpui_kit::test]
fn a_right_press_offers_what_was_pressed(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-menu", BLOCK, "cat", cx);
    right_press("words-1", cx);
    for row in [
        "chat-menu-Copy code",
        "chat-menu-Copy message",
        "chat-menu-Reply",
        "chat-menu-Find in chat",
        "chat-menu-Continue in Terminal",
        "chat-menu-Copy Context",
        "chat-menu-Split Pane Right",
        "chat-menu-Split Pane Down",
    ] {
        assert!(cx.debug_bounds(row).is_some(), "{row}");
    }
    // Nothing is selected, and the pane is alone.
    for row in [
        "chat-menu-Copy",
        "chat-menu-Add to Chat",
        "chat-menu-Close Pane",
        "chat-menu-Expand Pane",
    ] {
        assert!(cx.debug_bounds(row).is_none(), "{row}");
    }
    choose_row("chat-menu-Copy code", cx);
    assert_eq!(clipboard(cx), "make all");

    right_press("words-0", cx);
    assert!(cx.debug_bounds("chat-menu-Copy code").is_none());
    choose_row("chat-menu-Copy message", cx);
    assert_eq!(clipboard(cx), "how is it built");

    right_press("words-1", cx);
    choose_row("chat-menu-Reply", cx);
    assert!(cx.debug_bounds("reply-strip").is_some());

    right_press("words-1", cx);
    choose_row("chat-menu-Copy Context", cx);
    assert!(clipboard(cx).contains("started"), "{}", clipboard(cx));

    right_press("words-1", cx);
    choose_row("chat-menu-Split Pane Right", cx);
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.tab().map(|tab| tab.layout.panes().len()), Some(2));
        assert!(workbench.chat.is_some());
    });
    // Beside another pane, its own can be closed.
    right_press("words-1", cx);
    assert!(cx.debug_bounds("chat-menu-Close Pane").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    right_press("words-1", cx);
    choose_row("chat-menu-Continue in Terminal", cx);
    assert!(cx.debug_bounds("chat").is_none());
}

/// A window as the program opens it, with the kit's root, without which nothing can be selected.
fn rooted(cx: &mut TestAppContext) -> (Entity<Workbench>, &mut VisualTestContext) {
    let (plain, _) = workbench(cx);
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), Vec::new())),
            working_directory: Some("/".into()),
        };
        let font = FontConfig::default();
        let made = cx.new(|cx| Workbench::new(options, Backend::Local(None), font, window, cx));
        view = Some(made.clone());
        Root::new(made, window, cx)
    });
    drop(plain);
    cx.run_until_parked();
    (view.expect("a workbench"), cx)
}

#[gpui_kit::test]
fn a_selection_is_offered_where_it_was_pressed_and_dropped_elsewhere(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat_in("chat-menu-selection", BLOCK, "cat", (rooted, None), cx);
    let words = cx.debug_bounds("words-0").expect("words");
    let start = point(words.left() + px(1.), words.center().y);
    let end = point(words.left() + px(60.), words.center().y);
    let drag = |cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.refresh().expect("drawn");
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.refresh().expect("drawn");
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.refresh().expect("drawn");
    };
    drag(cx);
    right_press_at(point(words.left() + px(20.), words.center().y), cx);
    assert!(cx.debug_bounds("chat-menu-Copy").is_some());
    choose_row("chat-menu-Add to Chat", cx);
    let typed = super::chat_typed(&view, cx);
    assert!(typed.starts_with("> how"), "{typed:?}");

    drag(cx);
    right_press("words-1", cx);
    assert!(cx.debug_bounds("chat-menu-Copy").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    // It is gone, not only left out.
    right_press_at(point(words.left() + px(20.), words.center().y), cx);
    assert!(cx.debug_bounds("chat-menu-Copy").is_none());
}

/// The stand-in for an agent that did not start: a shell is there, as ready for a paste as an agent would be.
const LEFT_SHELL: &str = "exec env HISTFILE=/dev/null PS1='left> ' bash --norc --noprofile -i";

#[gpui_kit::test]
fn what_is_written_to_an_agent_that_is_gone_is_not_run_by_the_shell(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-gone", TOOLS, LEFT_SHELL, cx);
    wait_for(&view, "left>", cx);
    let marker = place.root.join("run");
    let command = format!("touch {}", marker.display());
    cx.simulate_input(&command);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    pass(cx);
    cx.refresh().expect("drawn");
    assert!(!marker.exists(), "run by the shell");
    assert!(cx.debug_bounds("not-sent").is_some());
    // What was written stays in the field, to be added to.
    assert_eq!(super::chat_typed(&view, cx), command);
    cx.simulate_input("!");
    assert_eq!(super::chat_typed(&view, cx), format!("{command}!"));
}

#[gpui_kit::test]
fn an_agent_that_ends_after_the_paste_gets_no_enter(cx: &mut TestAppContext) {
    // It takes the paste of `mend` and leaves; what reads then keeps what it is given.
    let script = concat!(
        "stty raw -echo\n",
        "printf '\\033[?2004h'\necho taking\n",
        "head -c 16 > \"$0.got\"\n",
        "exec cat > \"$0.after\"",
    );
    let (place, view, cx) = chat("chat-half-sent", TOOLS, script, cx);
    wait_for(&view, "taking", cx);
    cx.simulate_input("mend");
    cx.simulate_keystrokes("enter");
    let deadline = Instant::now() + Duration::from_secs(10);
    let after = place.root.join("bin/claude.after");
    cx.run_until_parked();
    while !after.exists() {
        assert!(Instant::now() < deadline, "the agent did not leave");
        std::thread::sleep(Duration::from_millis(20));
    }
    pass(cx);
    cx.refresh().expect("drawn");
    assert_eq!(std::fs::read_to_string(&after).expect("read"), "");
    // The message waits, and nothing sends it until the user says so.
    assert!(cx.debug_bounds("queued-0").is_some());
    assert!(cx.debug_bounds("queued-resume").is_some());
    assert!(cx.debug_bounds("not-sent").is_some());
}

#[gpui_kit::test]
fn an_answer_to_an_agent_that_is_gone_is_not_typed_into_the_shell(cx: &mut TestAppContext) {
    // It asked, and ended before it was answered.
    let script = format!(
        "printf '%s' '{}' > \"$ORCXIDE_STATUS.permission\"\necho waiting > \"$ORCXIDE_STATUS\"\n{LEFT_SHELL}",
        r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#
    );
    let (_place, view, cx) = chat("chat-gone-asked", TOOLS, &script, cx);
    wait_for(&view, "left>", cx);
    pass(cx);
    cx.refresh().expect("drawn");
    click_selector("allow", cx);
    pass(cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("not-sent").is_some());
    // It is still asked, and nothing is on the line of the shell.
    assert!(cx.debug_bounds("permission").is_some());
    let shows = view.update(cx, |workbench, cx| {
        let pane = workbench.chat.as_ref().expect("chat").pane;
        workbench.panes[&pane].view.read(cx).screen_text()
    });
    assert!(shows.trim_end().ends_with("left>"), "{shows}");
}

#[gpui_kit::test]
fn a_queued_message_is_not_steered_into_the_shell(cx: &mut TestAppContext) {
    // It works until it is told to leave.
    let script = format!(
        "echo working > \"$ORCXIDE_STATUS\"\nwhile [ ! -e \"$0.go\" ]; do sleep 0.05; done\n{LEFT_SHELL}"
    );
    let (place, view, cx) = chat("chat-gone-queued", TOOLS, &script, cx);
    // The status is looked at on a timer.
    pass(cx);
    let marker = place.root.join("run");
    let command = format!("touch {}", marker.display());
    cx.simulate_input(&command);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_some(), "not queued");
    std::fs::write(place.root.join("bin/claude.go"), "").expect("write");
    wait_for(&view, "left>", cx);
    click_selector("queued-steer-0", cx);
    pass(cx);
    cx.refresh().expect("drawn");
    assert!(!marker.exists(), "run by the shell");
    assert!(cx.debug_bounds("queued-0").is_some(), "the message is gone");
    assert!(cx.debug_bounds("not-sent").is_some());
}

/// A stand-in that writes down how it was started and then echoes what it is given.
const RECORDS: &str = "echo \"$*\" >> \"$(dirname \"$0\")/../started\"\ncat";

/// The pane of the chat, once the agent said it is done, `ago` before now, after a turn that was seen.
fn idle_since(view: &Entity<Workbench>, ago: Duration, cx: &mut VisualTestContext) -> u64 {
    let (pane, file) = cx.read_entity(view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("a chat");
        (chat.pane, chat.status_file.clone())
    });
    let at = std::time::SystemTime::now() - ago;
    let report = |state: &str, at| {
        std::fs::write(&file, state).expect("write");
        let held = std::fs::File::options().write(true).open(&file);
        held.expect("open").set_modified(at).expect("set");
    };
    report("working", std::time::SystemTime::now());
    cx.update(|window, cx| view.update(cx, |workbench, cx| workbench.follow_idle(window, cx)));
    report("done", at);
    pane
}

fn follow_idle(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| view.update(cx, |workbench, cx| workbench.follow_idle(window, cx)));
    cx.run_until_parked();
}

/// Let time pass until the terminal of the pane shows `expected` somewhere. The clock of the test keeps to the real
/// one: what the program gives up after a time on that clock would else be given up while a busy machine is still at it.
fn comes(view: &Entity<Workbench>, expected: &str, cx: &VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.executor().run_until_parked();
        let shown = cx.read_entity(view, |workbench, cx| {
            let pane = workbench.active_view().expect("a pane");
            pane.read(cx).screen_text()
        });
        if shown.contains(expected) {
            return;
        }
        assert!(Instant::now() < deadline, "no {expected:?} in {shown:?}");
        std::thread::sleep(Duration::from_millis(10));
        cx.executor().advance_clock(Duration::from_millis(10));
    }
}

const HOUR: Duration = Duration::from_hours(1);

/// Wait, in real time only, until the stand-in wrote down `times` starts and reads the terminal of `pane`. The clock
/// of the test stays where it is: what the program counts on it would else run out while the stand-in still starts.
fn starts(
    place: &Place,
    view: &Entity<Workbench>,
    pane: u64,
    times: usize,
    cx: &VisualTestContext,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.executor().run_until_parked();
        let written = std::fs::read_to_string(place.root.join("started")).unwrap_or_default();
        let reads = cx.read_entity(view, |w, cx| w.agent_reads(pane, Some("claude"), cx));
        if written.lines().count() >= times && reads {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "start {times} not seen: {written:?}, reads: {reads}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn a_chat_left_idle_is_stopped_and_the_next_message_starts_it_again(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-idle", TOOLS, RECORDS, cx);
    let pane = idle_since(&view, HOUR, cx);
    // The screen says "started" before the start is written down: stopped at once, it would not be.
    starts(&place, &view, pane, 1, cx);
    follow_idle(&view, cx);
    assert!(cx.read_entity(&view, |w, _| w.rests(pane)), "not stopped");
    comes(&view, "The agent was stopped to free memory.", cx);
    // The chat stays as it was, and nothing runs that closing would stop.
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("chat").is_some());
    cx.read_entity(&view, |w, cx| {
        assert_eq!(w.running_in(&[pane], cx).first(), None);
    });
    let started = || std::fs::read_to_string(place.root.join("started")).unwrap_or_default();
    assert_eq!(started().lines().count(), 1);

    cx.simulate_input("go on");
    cx.simulate_keystrokes("enter");
    // The message waits for the agent to read, and is given up after a time on the clock of the test.
    starts(&place, &view, pane, 2, cx);
    comes(&view, "go on", cx);
    assert!(
        started()
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("--resume s-9"))
    );
    assert!(!cx.read_entity(&view, |w, _| w.rests(pane)));
    assert_eq!(super::chat_typed(&view, cx), "");
}

#[gpui_kit::test]
fn an_idle_chat_is_started_again_at_once_when_asked(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-restart", TOOLS, RECORDS, cx);
    let pane = idle_since(&view, HOUR, cx);
    let stale = view.update(cx, |workbench, cx| workbench.restartable(cx));
    assert_eq!(stale, [pane]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.restart_chats(&stale, window, cx);
        });
    });
    starts(&place, &view, pane, 2, cx);
    let started = std::fs::read_to_string(place.root.join("started")).expect("started");
    assert!(
        started
            .lines()
            .nth(1)
            .is_some_and(|l| l.contains("--resume s-9"))
    );
    assert!(!cx.read_entity(&view, |w, _| w.rests(pane)));
}

#[gpui_kit::test]
fn a_chat_with_something_at_stake_is_not_stopped(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-stake", TOOLS, RECORDS, cx);
    let pane = idle_since(&view, HOUR, cx);
    let stake = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        view.update(cx, |workbench, cx| workbench.at_stake(pane, cx))
    };
    assert_eq!(stake(&view, cx), None);
    // What was pasted into the terminal after the last turn may still be in its field.
    cx.update(|_, cx| {
        let held = view.read(cx).active_view().expect("a terminal").clone();
        held.read(cx).paste("half a thought");
    });
    assert_eq!(stake(&view, cx), Some(Stake::Drafted));
    let pane = idle_since(&view, HOUR, cx);
    view.update(cx, |workbench, _| {
        let queue = workbench.sidebar.queued.entry(pane).or_default();
        queue.put_back("claude", "later".to_owned());
    });
    assert_eq!(stake(&view, cx), Some(Stake::Queued));
    view.update(cx, |workbench, _| workbench.sidebar.queued.clear());

    let transcript = place.root.join("claude/projects/p/s-9.jsonl");
    let add = |line: &str| {
        let mut file = std::fs::File::options()
            .append(true)
            .open(&transcript)
            .expect("open");
        std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes()).expect("write");
    };
    add(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"c","name":"CronCreate","input":{}}]}}"#,
    );
    assert_eq!(stake(&view, cx), Some(Stake::Scheduled));
    add(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"d","name":"CronDelete","input":{}}]}}"#,
    );
    add(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Bash","input":{"command":"serve","run_in_background":true}}]}}"#,
    );
    add(
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":"Command running in background with ID: bg1"}]}}"#,
    );
    assert_eq!(stake(&view, cx), Some(Stake::Background));
    follow_idle(&view, cx);
    assert!(!cx.read_entity(&view, |w, _| w.rests(pane)));
}

#[gpui_kit::test]
fn a_chat_is_not_stopped_before_its_time_or_when_never_is_chosen(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-never", TOOLS, RECORDS, cx);
    let pane = idle_since(&view, Duration::from_mins(29), cx);
    follow_idle(&view, cx);
    assert!(!cx.read_entity(&view, |w, _| w.rests(pane)));
    set(&view, cx, |chat| {
        chat.idle_stop = crate::config::IdleStop::Never;
    });
    let pane = idle_since(&view, 100 * HOUR, cx);
    follow_idle(&view, cx);
    assert!(!cx.read_entity(&view, |w, _| w.rests(pane)));
}

/// A conversation whose last request, `ago` before now, wrote a cache of an hour that holds `tokens`.
fn cached(ago: Duration, tokens: u64) -> String {
    let at = jiff::Timestamp::now() - jiff::SignedDuration::try_from(ago).expect("a time");
    format!(
        concat!(
            r#"{{"type":"user","message":{{"content":"mend it"}}}}"#,
            "\n",
            r#"{{"type":"assistant","timestamp":"{at}","message":{{"model":"claude-fable-5-2","content":[{{"type":"text","text":"Mended"}}],"usage":{{"input_tokens":{tokens},"cache_creation":{{"ephemeral_1h_input_tokens":10}},"cache_creation_input_tokens":10}}}}}}"#,
            "\n",
        ),
        at = at,
        tokens = tokens,
    )
}

#[gpui_kit::test]
fn a_long_idle_chat_of_claude_is_compacted_before_its_cache_expires(cx: &mut TestAppContext) {
    let minutes = Duration::from_mins(55);
    let (_place, view, cx) = chat("chat-compact", &cached(minutes, 250_000), RECORDS, cx);
    set(&view, cx, |chat| {
        chat.idle_stop = crate::config::IdleStop::Never;
    });
    idle_since(&view, minutes, cx);
    follow_idle(&view, cx);
    comes(&view, "/compact", cx);
}

#[gpui_kit::test]
fn a_stopped_chat_is_started_to_compact_and_stopped_again(cx: &mut TestAppContext) {
    let minutes = Duration::from_mins(55);
    let said = cached(minutes, 250_000);
    let (place, view, cx) = chat("chat-compact-rest", &said, RECORDS, cx);
    let pane = idle_since(&view, minutes, cx);
    // Stopped first, at thirty minutes, and compacted when the cache is about to expire.
    set(&view, cx, |chat| chat.idle_compaction = false);
    follow_idle(&view, cx);
    assert!(cx.read_entity(&view, |w, _| w.rests(pane)));
    set(&view, cx, |chat| chat.idle_compaction = true);
    let file = cx.read_entity(&view, |w, _| {
        w.chat.as_ref().expect("a chat").status_file.clone()
    });
    let held = std::fs::File::options()
        .write(true)
        .open(&file)
        .expect("open");
    held.set_modified(std::time::SystemTime::now() - minutes)
        .expect("set");
    follow_idle(&view, cx);
    comes(&view, "/compact", cx);
    assert!(!cx.read_entity(&view, |w, _| w.rests(pane)));
    let transcript = place.root.join("claude/projects/p/s-9.jsonl");
    let mut said = std::fs::File::options()
        .append(true)
        .open(transcript)
        .expect("open");
    std::io::Write::write_all(
        &mut said,
        b"{\"type\":\"system\",\"subtype\":\"compact_boundary\"}\n",
    )
    .expect("write");
    std::fs::write(&file, "done").expect("write");
    follow_idle(&view, cx);
    assert!(cx.read_entity(&view, |w, _| w.rests(pane)), "left running");
}

#[gpui_kit::test]
fn a_stopped_chat_stays_stopped_when_its_terminal_is_lost(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    first.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-rest-lost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _place = Place { root: root.clone() };
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(project.join("s-9.jsonl"), TOOLS).expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    crate::stand_in::write(
        root.join("bin/claude"),
        "#!/bin/sh\nprintf s-9 > \"${ORCXIDE_STATUS%.*}.session\"\nprintf '\\033[?2004h'\necho started\ncat\n",
    );
    let directory = orcxide_protocol::RuntimeDirectory::new(root.join("runtime"));
    let set_up = |workbench: &mut Workbench| {
        workbench.agent_path = Some(root.join("bin").into_os_string());
        workbench.status_directory = Some(root.join("status"));
        workbench.session_roots = Some(orcxide_core::Roots::under(&root));
    };
    let daemon = super::serve(&directory, &root);
    {
        let (view, cx) = super::connected_with(&directory, first, set_up);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let launch = workbench.launches().remove(0);
                workbench.start_agent(launch, window, cx);
            });
        });
        wait_for(&view, "started", cx);
        cx.simulate_keystrokes("ctrl-shift-j");
        cx.run_until_parked();
        let pane = idle_since(&view, HOUR, cx);
        follow_idle(&view, cx);
        assert!(cx.read_entity(&view, |w, _| w.rests(pane)));
        let client = crate::backend::Client::connect(&directory).expect("connect");
        super::until(cx, "saved", |_| {
            client
                .layout()
                .ok()
                .flatten()
                .is_some_and(|layout| layout.contains("\"resting\":\"s-9\""))
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    super::stop(&directory, daemon);

    second.executor().allow_parking();
    let daemon = super::serve(&directory, &root);
    let (view, cx) = super::connected_with(&directory, second, set_up);
    comes(&view, "The agent was stopped to free memory.", cx);
    cx.read_entity(&view, |workbench, _| {
        let pane = workbench.active_pane().expect("a pane");
        assert!(workbench.rests(pane));
    });
    super::stop(&directory, daemon);
}

#[gpui_kit::test]
fn an_agent_put_to_sleep_goes_on_when_shown_though_its_terminal_was_lost(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    first.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-sleep-lost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _place = Place { root: root.clone() };
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(project.join("s-9.jsonl"), TOOLS).expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    crate::stand_in::write(
        root.join("bin/claude"),
        "#!/bin/sh\ncase \"$*\" in *'--resume s-9'*) echo went-on;; *) printf s-9 > \"${ORCXIDE_STATUS%.*}.session\"; echo done > \"$ORCXIDE_STATUS\"; echo started;; esac\nexec cat\n",
    );
    let directory = orcxide_protocol::RuntimeDirectory::new(root.join("runtime"));
    let set_up = |workbench: &mut Workbench| {
        workbench.agent_path = Some(root.join("bin").into_os_string());
        workbench.status_directory = Some(root.join("status"));
        workbench.session_roots = Some(orcxide_core::Roots::under(&root));
    };
    let daemon = super::serve(&directory, &root);
    {
        let (view, cx) = super::connected_with(&directory, first, set_up);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let launch = workbench.launches().remove(0);
                workbench.start_agent(launch, window, cx);
            });
        });
        wait_for(&view, "started", cx);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.hibernation.after = Some(std::time::Duration::ZERO);
                workbench.hibernation.confirm = std::time::Duration::ZERO;
                workbench.show_tab(0, window, cx);
                workbench.hibernate(window, cx);
                workbench.hibernate(window, cx);
            });
        });
        let client = crate::backend::Client::connect(&directory).expect("connect");
        super::until(cx, "saved", |_| {
            client
                .layout()
                .ok()
                .flatten()
                .is_some_and(|layout| layout.contains("\"hibernated\""))
        });
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    super::stop(&directory, daemon);

    second.executor().allow_parking();
    let daemon = super::serve(&directory, &root);
    let (view, cx) = super::connected_with(&directory, second, set_up);
    let asleep = |workbench: &Workbench| {
        let pane = workbench.workspace().tabs[1].active;
        workbench.panes[&pane].hibernated.is_some()
    };
    super::until(cx, "brought back asleep", |cx| {
        cx.read_entity(&view, |w, _| w.workspace().tabs.len() == 2 && asleep(w))
    });
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.show_tab(1, window, cx));
    });
    wait_for(&view, "went-on", cx);
    assert!(!cx.read_entity(&view, |w, _| asleep(w)));
    super::stop(&directory, daemon);
}

/// The name of the tab of the chat.
fn named(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.read_entity(view, |workbench, _| {
        let workspace = &workbench.workspaces[workbench.active];
        workspace.tabs[workspace.current].chat_name.clone()
    })
}

/// Report `status` for the chat whose first request was `prompt`, and let the names follow.
fn asked(view: &Entity<Workbench>, prompt: &str, status: &str, cx: &mut VisualTestContext) {
    let file = cx.read_entity(view, |workbench, _| {
        workbench.chat.as_ref().expect("a chat").status_file.clone()
    });
    std::fs::write(file.with_extension("prompt"), prompt).expect("write");
    std::fs::write(&file, status).expect("write");
    cx.update(|_, cx| view.update(cx, |workbench, cx| workbench.follow_names(cx)));
    cx.run_until_parked();
}

const ASKED: &str = "Please fix the failing test of the parser and then write it down";

#[gpui_kit::test]
fn a_chat_is_named_after_its_first_message_and_then_by_its_agent(cx: &mut TestAppContext) {
    let titled = format!(
        "{TOOLS}\n{}",
        r#"{"type":"ai-title","aiTitle":"Parser test"}"#
    );
    let (_place, view, cx) = chat("chat-named", &titled, RECORDS, cx);
    // While the turn goes on the first message names it.
    asked(&view, ASKED, "working", cx);
    assert_eq!(
        named(&view, cx).as_deref(),
        Some("Please fix the failing test of the parser and…")
    );
    asked(&view, ASKED, "done", cx);
    assert_eq!(named(&view, cx).as_deref(), Some("Parser test"));
}

#[gpui_kit::test]
fn a_chat_keeps_its_first_message_as_name_where_names_are_not_made(cx: &mut TestAppContext) {
    let titled = format!(
        "{TOOLS}\n{}",
        r#"{"type":"ai-title","aiTitle":"Parser test"}"#
    );
    let (_place, view, cx) = chat("chat-unnamed", &titled, RECORDS, cx);
    set(&view, cx, |chat| chat.auto_name = false);
    asked(&view, "Fix it", "working", cx);
    asked(&view, "Fix it", "done", cx);
    assert_eq!(named(&view, cx).as_deref(), Some("Fix it"));
}

#[gpui_kit::test]
fn the_recipe_of_chat_names_writes_the_name(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-recipe", TOOLS, RECORDS, cx);
    let namer = place.root.join("namer");
    crate::stand_in::write(&namer, "#!/bin/sh\necho '## \"Parser fix\"'\n");
    view.update(cx, |workbench, _| {
        workbench.ai.config.custom_command = namer.display().to_string();
        let recipe = orcxide_core::source_ai::Recipe {
            agent: Some("custom".to_owned()),
            ..orcxide_core::source_ai::Recipe::default()
        };
        let actions = &mut workbench.ai.config.actions;
        actions.insert("conversation_name".to_owned(), recipe);
    });
    asked(&view, ASKED, "working", cx);
    super::until(cx, "named", |cx| {
        named(&view, cx).as_deref() == Some("Parser fix")
    });
}

/// A turn that ended with a reply.
const REPLIED: &str = concat!(
    r#"{"type":"user","message":{"content":"mend it"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Mended. Shall I run the tests?"}]}}"#,
    "\n",
);

/// What the field of the chat offers after a turn that was seen to work and end.
fn suggested(view: &Entity<Workbench>, cx: &mut VisualTestContext) -> Option<String> {
    let file = cx.read_entity(view, |workbench, _| {
        workbench.chat.as_ref().expect("a chat").status_file.clone()
    });
    for state in ["working", "done"] {
        std::fs::write(&file, state).expect("write");
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.follow_suggestions(window, cx));
        });
    }
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| {
        let chat = workbench.chat.as_ref().expect("a chat");
        chat.composer.suggestion.clone()
    })
}

#[gpui_kit::test]
fn the_next_message_is_suggested_and_taken_with_tab(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (place, view, cx) = chat("chat-suggest", REPLIED, RECORDS, cx);
    let predictor = place.root.join("predictor");
    crate::stand_in::write(
        &predictor,
        "#!/bin/sh\ncat >/dev/null\necho '\"run the tests\"'\n",
    );
    view.update(cx, |workbench, _| {
        workbench.ai.drafts.command = vec![predictor.display().to_string()];
    });
    set(&view, cx, |chat| chat.prompt_suggestions = false);
    assert_eq!(suggested(&view, cx), None);
    set(&view, cx, |chat| chat.prompt_suggestions = true);
    super::until(cx, "suggested", |cx| {
        suggested(&view, cx).as_deref() == Some("run the tests")
    });
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("accept-suggestion").is_some());

    cx.simulate_keystrokes("tab");
    assert_eq!(super::chat_typed(&view, cx), "run the tests");
    // Nothing was sent by it.
    let screen = cx.read_entity(&view, |workbench, cx| {
        let pane = workbench.active_view().expect("a pane");
        pane.read(cx).screen_text()
    });
    assert!(!screen.contains("run the tests"));
}

/// A turn that opened a pull request.
const OPENED: &str = concat!(
    r#"{"type":"user","message":{"content":"open it"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"p","name":"Bash","input":{"command":"gh pr create --fill"}}]}}"#,
    "\n",
    r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"p","content":"https://github.com/o/r/pull/3","is_error":false}]}}"#,
    "\n",
);

#[gpui_kit::test]
fn a_finished_ci_result_is_told_in_the_chat_until_the_lines_are_hidden(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (place, view, cx) = chat("chat-ci", OPENED, RECORDS, cx);
    let gh = place.root.join("gh");
    crate::stand_in::write(
        &gh,
        "#!/bin/sh\necho '{\"url\":\"https://github.com/o/r/pull/3\",\"headRefOid\":\"8d5f74b0aa\",\"statusCheckRollup\":[{\"__typename\":\"CheckRun\",\"name\":\"t\",\"status\":\"COMPLETED\",\"conclusion\":\"FAILURE\",\"detailsUrl\":\"u\"}]}'\n",
    );
    view.update(cx, |workbench, cx| {
        workbench.gh_program = vec![gh.display().to_string()];
        workbench.follow_ci(cx);
    });
    super::until(cx, "told", |cx| {
        cx.refresh().expect("drawn");
        cx.debug_bounds("ci-line-0").is_some()
    });
    assert!(cx.debug_bounds("ci-line-1").is_none());
    view.update(cx, |workbench, _| {
        workbench.set_settings_files(Some(crate::workbench::SettingsFiles {
            user: place.root.join("config.toml"),
            managed: place.root.join("managed.toml"),
        }));
    });
    click_selector("hide-ci-0", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("ci-line-0").is_none());
}

const SHOWS: &str = concat!(
    r#"{"type":"user","message":{"content":"draw it"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Sizes:\n::orcxide-visual{file=\"sizes-1.html\" title=\"Sizes\"}\nThat is all."}]}}"#,
    "\n",
);

#[gpui_kit::test]
fn a_page_that_a_reply_names_is_drawn_in_its_place(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (place, view, cx) = chat("chat-visuals", SHOWS, RECORDS, cx);
    let root = place.root.join("visuals");
    std::fs::create_dir_all(root.join("files")).expect("created");
    std::fs::write(root.join("files/sizes-1.html"), "<p>sizes</p>").expect("written");
    // Stands for the Chromium, which does not start here.
    let browser = place.root.join("browser");
    crate::stand_in::write(&browser, "#!/bin/sh\nexit 1\n");
    view.update(cx, |workbench, cx| {
        workbench.set_chat_visuals_directory(root.clone(), cx);
        cx.global_mut::<super::super::chat::visuals::Visuals>()
            .browser = Some(browser.clone());
        cx.notify();
    });
    super::until(cx, "shown", |cx| {
        cx.refresh().expect("drawn");
        !cx.update(|_, cx| {
            cx.global::<super::super::chat::visuals::Visuals>()
                .pages
                .borrow()
                .is_empty()
        })
    });
    let page = cx.update(|_, cx| {
        let visuals = cx.global::<super::super::chat::visuals::Visuals>();
        visuals.pages.borrow()[0].1.clone()
    });
    super::until(cx, "told", |cx| {
        cx.refresh().expect("drawn");
        page.update(cx, |page, _| page.unavailable())
    });
}

#[gpui_kit::test]
fn a_long_output_is_cut_until_all_of_it_is_asked_for_and_changes_are_copied(
    cx: &mut TestAppContext,
) {
    let long = "x".repeat(5_000);
    let said = TOOLS.replace("built", &long);
    let (_place, _view, cx) = chat("chat-long-output", &said, "cat", cx);
    let drawn = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
    };
    click_selector("run-1", cx);
    click_selector("tool-2", cx);
    drawn(cx);
    click_selector("full-output", cx);
    drawn(cx);
    assert!(cx.debug_bounds("full-output").is_none());
    click_selector("tool-2", cx);
    click_selector("tool-1", cx);
    drawn(cx);
    click_selector("copy-diff", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("-old\n+new"));
}

#[gpui_kit::test]
fn all_that_waits_is_sent_as_one_message(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-send-all", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    for text in ["first", "second"] {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }
    cx.refresh().expect("drawn");
    click_selector("queued-send-all", cx);
    let got = place.root.join("bin/claude.got");
    for _ in 0..500 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let sent = std::fs::read_to_string(&got).unwrap_or_default();
        if sent.contains('\r') {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let sent = std::fs::read_to_string(&got).unwrap_or_default();
    assert!(
        sent.contains("Queued 1\n\nfirst\n\n---\n\nQueued 2\n\nsecond"),
        "{sent:?}"
    );
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_none());
}

#[gpui_kit::test]
fn the_chat_of_a_bot_has_its_own_setting_for_follow_ups(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-bot-queue-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let bots = orcxide_core::Bots::new(root.join("bots"));
    bots.create("Rex", super::claude_bot()).expect("made");
    let home = bots.list().remove(0).home;
    let started = (workbench as Window, Some(home));
    let (place, view, cx) = chat_in("chat-bot-queue", TOOLS, BUSY, started, cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.bots.store = Some(bots);
            workbench.read_bots();
        });
    });
    wait_for(&view, "taking", cx);
    let got = place.root.join("bin/claude.got");
    // Follow-ups of the other chats are queued; a bot reads them at its next step.
    cx.simulate_input("now");
    cx.simulate_keystrokes("enter");
    for _ in 0..500 {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        if std::fs::read_to_string(&got).is_ok_and(|got| got.contains("now")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(std::fs::read_to_string(&got).expect("got").contains("now"));
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.set_bot_follow_ups(true)));
    cx.simulate_input("later");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("queued-0").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// A Codex that runs as `thread`, whose app server takes it back and writes what it is asked.
fn codex_stand_in(root: &std::path::Path, thread: &str) {
    let asked = root.join("asked");
    crate::stand_in::write(
        root.join("bin/codex"),
        &format!(
            r#"#!/bin/sh
case " $* " in
*" app-server "*)
    while IFS= read -r line; do
        printf '%s\n' "$line" >> '{asked}'
        id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
        case $line in
            *'"initialize"'*) echo "{{\"id\":$id,\"result\":{{}}}}" ;;
            *thread/resume*) echo "{{\"id\":$id,\"result\":{{\"thread\":{{\"historyMode\":\"paginated\"}}}}}}" ;;
            *thread/revert*) echo "{{\"id\":$id,\"result\":{{\"thread\":{{\"id\":\"{thread}\"}}}}}}" ;;
        esac
    done
    exit ;;
esac
printf {thread} > "${{ORCXIDE_STATUS%.*}}.session"
printf '\033[?2004h'
echo started
cat
"#,
            asked = asked.display(),
        ),
    );
}

/// Codex takes the history of its thread back itself, asked over its app server.
#[gpui_kit::test]
fn a_chat_of_codex_is_rewound_by_its_app_server(cx: &mut TestAppContext) {
    const THREAD: &str = "01a2bf6b-33fb-7f83-a5e3-e2f94683f5e1";
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-codex-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let day = root.join("codex/sessions/2026/12/29");
    std::fs::create_dir_all(&day).expect("directory");
    let prompt = |turn: &str, words: &str| {
        format!(
            "{}\n{}\n",
            serde_json::json!({"type": "response_item", "payload": {"type": "message",
                "role": "user", "content": [{"type": "input_text", "text": words}]}}),
            serde_json::json!({"type": "event_msg", "payload": {"type": "item_completed",
                "turn_id": turn, "item": {"type": "UserMessage",
                "content": [{"type": "text", "text": words}]}}}),
        )
    };
    let meta = serde_json::json!({"type": "session_meta",
        "payload": {"id": THREAD, "history_mode": "paginated"}});
    let said = format!(
        "{meta}\n{}{}",
        prompt("turn-1", "one"),
        prompt("turn-2", "two")
    );
    let rollout = day.join(format!("rollout-2026-12-29T10-30-03-{THREAD}.jsonl"));
    std::fs::write(rollout, said).expect("write");
    let place = Place { root: root.clone() };
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let asked = root.join("asked");
    codex_stand_in(&root, THREAD);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", &*cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    let shown = |selector: &'static str, cx: &mut VisualTestContext| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while {
            cx.run_until_parked();
            cx.refresh().expect("drawn");
            cx.debug_bounds(selector).is_none()
        } {
            assert!(Instant::now() < deadline, "no {selector}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // The first turn can be taken back too.
    shown("rewind-0", cx);
    click_selector("rewind-1", cx);
    shown("rewind-confirm", cx);
    assert!(!asked.exists(), "nothing before the answer");
    click_selector("rewind-confirm", cx);
    let deadline = Instant::now() + Duration::from_secs(10);
    let words = loop {
        cx.run_until_parked();
        let words = cx.read_entity(&view, |workbench, cx| {
            let chat = workbench.chat.as_ref()?;
            Some(chat.composer.input.read(cx).value().to_string())
        });
        if words.as_deref() == Some("two") {
            break words;
        }
        assert!(Instant::now() < deadline, "not rewound: {words:?}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(words.as_deref(), Some("two"));
    let asked = std::fs::read_to_string(&asked).expect("asked");
    assert!(
        asked.contains("thread/revert") && asked.contains(r#""beforeTurnId":"turn-2""#),
        "{asked}"
    );
    drop(place);
}

#[gpui_kit::test]
fn a_long_message_of_the_user_is_folded_until_asked_for(cx: &mut TestAppContext) {
    let long = "line\\n\\n".repeat(30);
    let said =
        format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{long}\"}}}}\n");
    let (_place, _view, cx) = chat("chat-fold", &said, "cat", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let folded = cx.debug_bounds("fold-0").expect("the message").size.height;
    assert!(folded <= px(176.), "{folded:?}");
    let button = cx.debug_bounds("unfold-0").expect("the button");
    let at = point(button.right() - px(12.), button.center().y);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let whole = cx.debug_bounds("fold-0").expect("the message").size.height;
    assert!(whole > folded, "{whole:?}");
}

#[gpui_kit::test]
fn up_in_the_empty_field_brings_back_what_was_sent(cx: &mut TestAppContext) {
    let (_place, view, cx) = chat("chat-recall", &long_talk(2), "cat", cx);
    drawn(cx);
    let field = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            let chat = workbench.chat.as_ref().expect("chat");
            chat.composer.input.read(cx).value().to_string()
        })
    };
    cx.simulate_keystrokes("up");
    assert_eq!(field(cx), "prompt 1");
    cx.simulate_keystrokes("up");
    assert_eq!(field(cx), "prompt 0");
    cx.simulate_keystrokes("down down");
    assert_eq!(field(cx), "");
}

#[gpui_kit::test]
fn the_size_of_the_text_of_the_chat_is_stepped_from_the_chat(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-appearance", &long_talk(1), "cat", cx);
    drawn(cx);
    assert!(cx.debug_bounds("chat-appearance").is_some());
    let files = crate::workbench::SettingsFiles {
        user: place.root.join("config.toml"),
        managed: place.root.join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            let size = workbench.prefs.chat.text_size;
            workbench.step_chat_text(Some(1.), window, cx);
            assert!((workbench.prefs.chat.text_size - size - 1.).abs() < f32::EPSILON);
            workbench.step_chat_text(None, window, cx);
            assert!((workbench.prefs.chat.text_size - size).abs() < f32::EPSILON);
        });
    });
}

/// What was said before `/clear` stays in sight above the line that says so, as in Orca.
#[gpui_kit::test]
fn what_was_cleared_away_stays_above_its_line(cx: &mut TestAppContext) {
    let script = r#"beside="${ORCXIDE_STATUS%.*}"
printf '%s\n' '{"type":"user","uuid":"u1","message":{"role":"user","content":"old words"}}' > "$(dirname "$ORCXIDE_STATUS")/../claude/projects/p/s-8.jsonl"
: > "$beside.structured"
echo '{"earlier":["s-8"]}' > "$beside.live""#;
    let said = "{\"type\":\"user\",\"uuid\":\"u2\",\"message\":{\"role\":\"user\",\"content\":\"new words\"}}\n";
    let (_place, view, cx) = chat("chat-cleared", said, &format!("{script}\nsleep 60"), cx);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        let texts = view.update(cx, |workbench, _| {
            let messages = workbench.chat.as_ref().map(|chat| &chat.messages);
            messages.map_or_else(Vec::new, |messages| {
                messages.iter().map(|m| m.text.clone()).collect()
            })
        });
        if texts == ["old words", "", "new words"] {
            break;
        }
        assert!(Instant::now() < until, "{texts:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cx.debug_bounds("aside-1").is_some());
    // The conversation that runs can not go back to what was cleared away, but can to before its own first words.
    assert!(cx.debug_bounds("rewind-0").is_none());
}

#[gpui_kit::test]
fn formulas_are_set_and_a_page_in_a_block_can_be_previewed(cx: &mut TestAppContext) {
    let text = "Euler wrote \\(e^{i\\pi}=-1\\):\n\n$$\\int_0^1 x\\,dx$$\n\n```html\n<!doctype html>\n<p>hi</p>\n```\n";
    let said = serde_json::json!({
        "type": "assistant",
        "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] },
    });
    let (place, view, cx) = chat("chat-rich", &format!("{said}\n"), "cat", cx);
    // Stands for the Chromium, which does not start here.
    let browser = place.root.join("browser");
    crate::stand_in::write(&browser, "#!/bin/sh\nexit 1\n");
    view.update(cx, |workbench, cx| {
        workbench.set_chat_visuals_directory(place.root.join("visuals"), cx);
        cx.global_mut::<super::super::chat::visuals::Visuals>()
            .browser = Some(browser.clone());
        cx.notify();
    });
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("formula").is_some());
    assert!(cx.debug_bounds("html-page-3298534883328").is_none());
    click_selector("html-preview-3298534883328", cx);
    super::until(cx, "refused", |cx| {
        cx.refresh().expect("drawn");
        cx.debug_bounds("html-unavailable-3298534883328").is_some()
    });
    click_selector("html-code-3298534883328", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("html-page-3298534883328").is_none());
}

#[gpui_kit::test]
fn a_heic_picture_is_attached_as_a_jpeg_copy(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-heic", "", "cat", cx);
    let heic = heic_rs::encode(
        &heic_rs::Image {
            data: [10u8, 120, 200].repeat(64 * 64),
            width: 64,
            height: 64,
            layout: heic_rs::PixelLayout::Rgb8,
        },
        &heic_rs::EncodeOptions::lossy(90),
    )
    .expect("encoded");
    let photo = place.root.join("photo.HEIC");
    let broken = place.root.join("broken.heic");
    std::fs::write(&photo, heic).expect("write");
    std::fs::write(&broken, b"not one").expect("write");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.attach(&[photo.clone(), broken.clone()], cx);
        });
    });
    let attached = |cx: &mut VisualTestContext| {
        view.update(cx, |workbench, _| {
            let chat = workbench.chat.as_ref().expect("chat");
            chat.composer.attached.clone()
        })
    };
    super::until(cx, "converted", |cx| attached(cx).len() == 2);
    cx.refresh().expect("drawn");
    // Each shows itself, and is pressed to be seen large.
    click_selector("attached-picture-0", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("enlarged-picture").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("enlarged-picture").is_none());
    let attached = attached(cx);
    assert_eq!(attached[0].extension().expect("named"), "jpg");
    assert!(
        std::fs::read(&attached[0])
            .expect("kept")
            .starts_with(&[0xff, 0xd8])
    );
    // One that cannot be read goes as it is.
    assert_eq!(attached[1], broken);
}

#[gpui_kit::test]
fn escape_stops_the_agent_on_the_second_press_as_set(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-escape-stop", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    let got = place.root.join("bin/claude.got");
    let escapes = || {
        let read = std::fs::read(&got).unwrap_or_default();
        read.split(|b| *b == 27).count() - 1
    };
    let armed = |cx: &mut VisualTestContext| {
        cx.refresh().expect("drawn");
        cx.debug_bounds("escape-again").is_some()
    };
    press(cx, "escape");
    assert!(armed(cx));
    // The wait runs out: the next press asks again.
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert!(!armed(cx));
    press(cx, "escape");
    assert!(armed(cx));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(escapes(), 0);
    press(cx, "escape");
    assert!(!armed(cx));
    pass(cx);
    let stopped = escapes();
    assert!(stopped > 0);

    set(&view, cx, |c| {
        c.escape_to_stop = crate::config::EscapeStop::Ignore;
    });
    press(cx, "escape");
    assert!(!armed(cx));
    pass(cx);
    assert_eq!(escapes(), stopped);

    set(&view, cx, |c| {
        c.escape_to_stop = crate::config::EscapeStop::Stop;
    });
    press(cx, "escape");
    assert!(!armed(cx));
    pass(cx);
    assert!(escapes() > stopped);
}

#[gpui_kit::test]
fn a_mermaid_block_of_a_reply_is_drawn_and_enlarged(cx: &mut TestAppContext) {
    let said = [
        serde_json::json!({"type": "user", "message": {"role": "user", "content": "draw"}}),
        serde_json::json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "text", "text": "```mermaid\ngraph TD\n  A-->B\n```"},
        ]}}),
    ]
    .map(|record| format!("{record}\n"))
    .concat();
    let (place, _view, cx) = chat("chat-mermaid", &said, "cat", cx);
    // A stand-in for `mmdc` that draws a picture of 2 by 2.
    let program = place.root.join("bin/mmdc");
    crate::stand_in::write(
        &program,
        "#!/bin/sh\nbase64 -d > \"$4\" <<X\niVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==\nX\n",
    );
    cx.update(|_, cx| {
        cx.set_global(crate::workbench::file_view::diagrams::Mmdc(
            program.into_os_string(),
        ));
        // It was drawn once already, by whatever the search path holds.
        let chats = cx.global::<crate::workbench::chat::rows::ChatDiagrams>();
        chats.drawn.forget_failed();
    });
    let begun = Instant::now();
    loop {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        if cx.debug_bounds("markdown-diagram").is_some() {
            break;
        }
        assert!(begun.elapsed() < Duration::from_secs(30), "no diagram");
        std::thread::sleep(Duration::from_millis(20));
    }
    click_selector("markdown-diagram", cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("enlarged-picture").is_some());
}

#[gpui_kit::test]
fn the_send_button_sends_what_is_written(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-send-button", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    let got = place.root.join("bin/claude.got");
    cx.refresh().expect("drawn");
    // While the agent works and nothing is written, Stop stands there.
    assert!(cx.debug_bounds("stop-agent").is_some());
    assert!(cx.debug_bounds("send-message").is_none());
    set(&view, cx, |c| c.queue_follow_ups = false);
    cx.simulate_input("by the button");
    cx.refresh().expect("drawn");
    click_selector("send-message", cx);
    pass(cx);
    let sent = std::fs::read_to_string(&got).unwrap_or_default();
    assert!(sent.contains("by the button"), "{sent}");
    assert_eq!(super::chat_typed(&view, cx), "");
}

#[gpui_kit::test]
fn a_draft_and_its_files_are_kept_with_the_layout(cx: &mut TestAppContext) {
    let (place, view, cx) = chat("chat-draft-kept", TOOLS, BUSY, cx);
    wait_for(&view, "taking", cx);
    let note = place.root.join("note.txt");
    std::fs::write(&note, "a note").expect("write");
    cx.simulate_input("half written");
    view.update(cx, |workbench, cx| {
        workbench
            .chat
            .as_mut()
            .expect("chat")
            .composer
            .attached
            .push(note.clone());
        cx.notify();
    });
    cx.refresh().expect("drawn");
    cx.run_until_parked();
    // Panes are kept by their sessions, which only the daemon gives.
    view.update(cx, |workbench, _| {
        let pane = workbench.chat.as_ref().expect("chat").pane;
        workbench.panes.get_mut(&pane).expect("pane").session = Some(7);
    });
    let kept = view.read_with(cx, |workbench, _| {
        let tab = workbench.tab().expect("tab");
        workbench.message_drafts_to_save(&tab.layout)
    });
    let [(_, draft)] = kept.as_slice() else {
        panic!("{kept:?}");
    };
    assert_eq!(draft.text, "half written");
    assert_eq!(draft.attached, [note]);
}

/// Codex asks and goes on working: the card stands beside the message box, and is skipped for good.
#[gpui_kit::test]
fn a_question_of_codex_that_does_not_wait_is_shown_and_skipped(cx: &mut TestAppContext) {
    const THREAD: &str = "01a2bf6b-33fb-7f83-a5e3-e2f94683f5e2";
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-chat-later-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let day = root.join("codex/sessions/2026/12/29");
    std::fs::create_dir_all(&day).expect("directory");
    let arguments =
        serde_json::json!({"questions": [{"title": "Which way?", "options": ["left"]}]});
    let lines = [
        serde_json::json!({"type": "session_meta", "payload": {"id": THREAD}}),
        serde_json::json!({"type": "response_item", "payload": {"type": "message",
            "role": "user", "content": [{"type": "input_text", "text": "go"}]}}),
        serde_json::json!({"type": "response_item", "payload": {"type": "function_call",
            "name": "request_user_input_async", "call_id": "q1",
            "arguments": arguments.to_string()}}),
    ];
    let mut said = String::new();
    for line in &lines {
        let _ = writeln!(said, "{line}");
    }
    let rollout = day.join(format!("rollout-2026-12-29T10-30-03-{THREAD}.jsonl"));
    std::fs::write(rollout, said).expect("write");
    let place = Place { root: root.clone() };
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    codex_stand_in(&root, THREAD);
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.status_directory = Some(root.join("status"));
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            let launch = workbench.launches().remove(0);
            workbench.start_agent(launch, window, cx);
        });
    });
    wait_for(&view, "started", &*cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    let deadline = Instant::now() + Duration::from_secs(10);
    while {
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        cx.debug_bounds("skip-question").is_none()
    } {
        assert!(Instant::now() < deadline, "no question");
        cx.executor().advance_clock(Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(cx.debug_bounds("answer-0-0").is_some());
    assert!(cx.debug_bounds("send-message").is_some());
    click_selector("skip-question", cx);
    assert!(cx.debug_bounds("question-card").is_none());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.read_question(window, cx));
    });
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("question-card").is_none());
    drop(place);
}

#[gpui_kit::test]
fn a_chat_at_a_limit_goes_on_under_the_account_it_is_switched_to(cx: &mut TestAppContext) {
    let said = concat!(
        r#"{"type":"assistant","isApiErrorMessage":true,"timestamp":"2026-03-02T09:00:00Z","message":{"content":[{"type":"text","text":"You've hit your session limit · resets 3pm (UTC)"}]}}"#,
        "\n",
    );
    let (place, view, cx) = chat("chat-limit-account", said, "cat", cx);
    let work = place.root.join("work");
    std::fs::create_dir_all(work.join("projects/p")).expect("directory");
    std::fs::write(work.join("projects/p/s-9.jsonl"), said).expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.agents.accounts = vec![crate::config::Account {
                agent: "claude".to_owned(),
                name: "work".to_owned(),
                directory: work.clone(),
            }];
            let pane = workbench.chat.as_ref().expect("a chat").pane;
            workbench.switch_chat_account(pane, "claude", Some("work"), window, cx);
        });
    });
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        let agent = workbench.tab().and_then(|tab| tab.agent.as_deref());
        assert_eq!(agent, Some("claude:work"));
    });
}
