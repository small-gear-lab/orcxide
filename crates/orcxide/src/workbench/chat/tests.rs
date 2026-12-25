//! The chat, with a program in the place of Claude Code and a conversation written for it.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::{click_selector, wait_for, workbench};
use crate::workbench::Workbench;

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
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("claude/projects/p");
    std::fs::create_dir_all(&project).expect("directory");
    std::fs::write(project.join("s-9.jsonl"), said).expect("write");
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let script = format!(
        "#!/bin/sh\nprintf s-9 > \"${{ORCXIDE_STATUS%.*}}.session\"\necho started\n{script}\n"
    );
    crate::stand_in::write(root.join("bin/claude"), &script);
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
    cx.simulate_keystrokes("ctrl-shift-m");
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    (Place { root }, view, cx)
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
    let (_place, view, cx) = chat("chat-tools", TOOLS, "exec cat", cx);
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
    let (_place, view, cx) = chat("chat-find", TOOLS, "exec cat", cx);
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

/// Claude Code that is at work until `done` appears, and keeps what it is sent.
const BUSY: &str = "echo working > \"$ORCXIDE_STATUS\"\nstty -icanon -echo\nprintf '\\033[?2004h'\necho taking\n(while [ ! -e \"$0.done\" ]; do sleep 0.05; done; echo done > \"$ORCXIDE_STATUS\") &\nexec cat > \"$0.got\"";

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
    let (_place, view, cx) = chat("chat-earlier", &said, "exec cat", cx);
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
