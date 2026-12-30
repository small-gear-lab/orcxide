//! The orchestration Runs of the chats of a bot, with a daemon: which of them go to the Home Chat, and when.

use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::{Bot, BotSettings, ChatResults, HomeChat};
use orcxide_protocol::RuntimeDirectory;
use serde_json::{Value, json};

use super::super::Workbench;
use super::{connected, press, serve, stop};
use crate::backend::Backend;
use crate::status::session_file;

/// The status file of the shown terminal and the number of its session.
fn shown(view: &Entity<Workbench>, cx: &VisualTestContext) -> (PathBuf, u64) {
    cx.read_entity(view, |this, _| {
        let tab = this.tab().expect("a tab");
        let session = this.panes[&tab.active].session.expect("in the daemon");
        (tab.status_file.clone().expect("an agent"), session)
    })
}

/// The agent behind `file` waits for input, in the conversation `id`.
fn says(file: &Path, id: &str) {
    std::fs::create_dir_all(file.parent().expect("a directory")).expect("directory");
    std::fs::write(file, "done").expect("status");
    std::fs::write(session_file(file), id).expect("session");
}

/// A Run with a worker at work, coordinated by the terminal `session`.
fn coordinates(state: &Path, daemon: &str, session: u64, file: &Path) {
    let handle = format!("term_{session}");
    let terminals = json!({handle.clone(): {"daemon": daemon, "status_file": file}});
    let kept = json!({
        "runs": [{"id": "run_1", "coordinator_handle": handle, "daemon": daemon}],
        "dispatches": [{"id": "ctx_1", "run_id": "run_1", "status": "dispatched", "daemon": daemon}],
        "terminals": terminals,
    });
    std::fs::write(state, kept.to_string()).expect("state");
}

fn coordinator(state: &Path) -> Value {
    let kept = std::fs::read_to_string(state).expect("state");
    let kept: Value = serde_json::from_str(&kept).expect("json");
    kept["runs"][0]["coordinator_handle"].clone()
}

fn scout(bots: &orcxide_core::Bots) -> Bot {
    let settings = BotSettings {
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
    bots.create("Scout", settings).expect("made")
}

/// A directory of this test, with a stand-in for Claude.
fn stand_in_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-runs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).expect("directory");
    let root = root.canonicalize().expect("canonical");
    crate::stand_in::write(root.join("bin/claude"), "#!/bin/sh\nexec cat\n");
    root
}

#[gpui_kit::test]
fn the_runs_of_a_closed_replaced_or_deleted_chat_of_a_bot_go_to_its_home_chat(
    cx: &mut TestAppContext,
) {
    let root = stand_in_root();
    let directory = RuntimeDirectory::new(root.join("run"));
    let daemon = serve(&directory, &root);
    let bots = orcxide_core::Bots::new(root.join("bots"));
    let scout = scout(&bots);
    let (view, cx) = connected(&directory, cx);
    let since = cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(root.join("bin").into_os_string());
            this.status_directory = Some(root.join("status"));
            this.bots.store = Some(bots.clone());
            this.bots.automations = Some(crate::automations::Store::new(root.join("store")));
            this.read_bots();
            this.focus_active(window, cx);
            cx.notify();
            match &this.backend {
                Backend::Daemon(client) => client.since.clone(),
                Backend::Local(_) => unreachable!(),
            }
        })
    });
    cx.run_until_parked();
    std::fs::create_dir_all(root.join("store")).expect("store");
    let state = root.join("store/orchestration-state.json");
    let follow = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |this, cx| this.follow_runs(cx)));
    };
    let side_chat = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                assert!(this.start_bot_chat(&scout, None, window, cx));
            });
        });
        cx.run_until_parked();
        shown(&view, cx)
    };
    let owed = || {
        let owed = ChatResults::new(&scout.home).owed();
        owed.last().map(|result| result.words.clone())
    };

    press("bot-0", cx);
    let (home_file, home) = shown(&view, cx);
    says(&home_file, "home-1");

    // A side chat is closed: the Home Chat takes its Run.
    let (file, side) = side_chat(cx);
    says(&file, "side-1");
    coordinates(&state, &since, side, &file);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let pane = this.tab().expect("a tab").active;
            this.close_panes(&[pane], window, cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(coordinator(&state), Value::Null);
    let said = owed().expect("told");
    assert!(
        said.contains("chat:side-1") && said.contains("closed."),
        "{said}"
    );
    follow(cx);
    assert_eq!(coordinator(&state), format!("term_{home}"));

    // A side chat is deleted.
    let (file, side) = side_chat(cx);
    says(&file, "side-2");
    coordinates(&state, &since, side, &file);
    cx.update(|window, cx| view.update(cx, |this, cx| this.delete_chat("side-2", window, cx)));
    cx.run_until_parked();
    let said = owed().expect("told");
    assert!(
        said.contains("chat:side-2") && said.contains("deleted."),
        "{said}"
    );
    follow(cx);
    assert_eq!(coordinator(&state), format!("term_{home}"));

    // The Home Chat is replaced by a new one, which takes what the old one coordinated.
    coordinates(&state, &since, home, &home_file);
    let replaced = HomeChat {
        agent: "claude".to_owned(),
        tab: Some(home_file),
        session: Some("home-1".to_owned()),
    };
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            replaced.write(&scout.home).expect("kept");
            assert!(this.start_home_chat(&scout, None, window, cx));
        });
    });
    cx.run_until_parked();
    let (new_file, new_home) = shown(&view, cx);
    assert_ne!(new_home, home);
    let said = owed().expect("told");
    assert!(
        said.contains("(chat:home-1)") && said.contains("replaced."),
        "{said}"
    );
    says(&new_file, "home-2");
    follow(cx);
    assert_eq!(coordinator(&state), format!("term_{new_home}"));

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}
