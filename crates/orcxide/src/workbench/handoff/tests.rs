//! "Hand off to agent", with programs in the place of the agents.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::{click_selector, workbench};
use crate::workbench::Workbench;

const SAID: &str = concat!(
    r#"{"type":"user","message":{"role":"user","content":"paint the fence"}}"#,
    "\n",
    r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Half of it is painted."}]}}"#,
    "\n",
);

/// Each writes what it was started with beside itself. Claude Code takes pasted text and shows what reaches it.
const CODEX: &str = "#!/bin/sh\nprintf '%s' \"$*\" > \"$0.got\"\nexec cat\n";
const CLAUDE: &str = "#!/bin/sh\nprintf '%s' \"$*\" > \"$0.got\"\nstty raw -echo\nprintf '\\033[?2004hready'\nexec cat -v\n";

struct Place {
    root: PathBuf,
    transcript: PathBuf,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn opened<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Place, Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directories");
    crate::stand_in::write(root.join("bin/claude"), CLAUDE);
    crate::stand_in::write(root.join("bin/codex"), CODEX);
    let transcript = root.join("said.jsonl");
    std::fs::write(&transcript, SAID).expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.agent_path = Some(root.join("bin").into_os_string());
            workbench.session_roots = Some(orcxide_core::Roots::under(&root));
            workbench.status_directory = Some(root.join("status"));
        });
    });
    (Place { root, transcript }, view, cx)
}

fn until(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if done(cx) {
            break;
        }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.refresh().expect("drawn");
}

/// Start Claude Code, have it report its conversation, and ask to hand that off.
fn ask(place: &Place, view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let mut launches = workbench.launches().into_iter();
            let launch = launches.find(|l| l.id == Some("claude")).expect("claude");
            workbench.start_agent(launch, window, cx);
            let pane = workbench.active_pane().expect("a pane");
            let file = workbench.panes[&pane].status_file.clone().expect("a file");
            std::fs::write(
                file.with_extension("transcript"),
                place.transcript.to_str().expect("UTF-8"),
            )
            .expect("write");
            workbench.hand_off_pane(pane, window, cx);
        });
    });
    until(cx, "no dialog", |cx| {
        cx.read_entity(view, |workbench, _| workbench.handing.is_some())
    });
}

#[gpui_kit::test]
fn another_agent_is_started_with_where_the_transcript_is(cx: &mut TestAppContext) {
    let (place, view, cx) = opened("hand-codex", cx);
    ask(&place, &view, cx);
    let got = place.root.join("bin/codex.got");
    assert!(!got.exists(), "an agent ran unasked");
    click_selector("hand-off-codex", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("hand-off-full", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("hand-off-start", cx);
    until(cx, "not started", |_| {
        std::fs::read_to_string(&got)
            .is_ok_and(|got| got.contains("workspace do not provide enough information"))
    });
    let got = std::fs::read_to_string(&got).expect("read");
    assert!(
        got.contains("Read the complete original session transcript"),
        "{got}"
    );
    assert!(
        got.contains(place.transcript.to_str().expect("UTF-8")),
        "{got}"
    );
    assert!(got.contains("Last user prompt: paint the fence"), "{got}");
    assert!(
        got.contains("Last assistant update: Half of it is painted."),
        "{got}"
    );
    assert_eq!(
        std::fs::read_to_string(&place.transcript).expect("read"),
        SAID
    );
}

#[gpui_kit::test]
fn claude_code_is_given_it_unsent_and_cancel_starts_nothing(cx: &mut TestAppContext) {
    let (place, view, cx) = opened("hand-claude", cx);
    ask(&place, &view, cx);
    let tabs = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, _| workbench.workspace().tabs.len())
    };
    let before = tabs(cx);
    click_selector("hand-off-cancel", cx);
    cx.run_until_parked();
    assert_eq!(tabs(cx), before);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let pane = workbench.active_pane().expect("a pane");
            workbench.hand_off_pane(pane, window, cx);
        });
    });
    until(cx, "no dialog", |cx| {
        cx.read_entity(&view, |workbench, _| workbench.handing.is_some())
    });
    click_selector("hand-off-start", cx);
    let shown = |cx: &mut VisualTestContext| {
        cx.read_entity(&view, |workbench, cx| {
            let pane = workbench.active_view().expect("a pane");
            pane.read(cx).retained_text().replace('\n', "")
        })
    };
    until(cx, "not drafted", |cx| shown(cx).contains("^[[201~"));
    assert_eq!(tabs(cx), before + 1);
    // Long enough for a return to arrive, were one sent.
    for _ in 0..20 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let shown = shown(cx);
    assert!(!shown.contains("^[[201~^M"), "{shown}");
}
