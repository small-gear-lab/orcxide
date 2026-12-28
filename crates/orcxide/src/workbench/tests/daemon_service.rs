//! The restart of the daemon from the window, and the sessions in the settings, with a daemon of the test.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::Places;
use orcxide_protocol::RuntimeDirectory;

use super::super::settings::Section;
use super::super::{SettingsFiles, Workbench};
use super::{asked, connected_with, press, serve, shape, stop, until, wait_for, workbench};
use crate::backend::Backend;
use crate::i18n::tr;
use crate::service::Service;

type Daemons = Arc<Mutex<Vec<JoinHandle<std::io::Result<bool>>>>>;

/// A service whose daemons run in this process.
fn service(directory: &RuntimeDirectory, root: &Path, daemons: &Daemons) -> Service {
    let (root, daemons) = (root.to_owned(), daemons.clone());
    Service {
        directory: directory.clone(),
        start: Arc::new(move |directory: &RuntimeDirectory| {
            let places = Places {
                registry: root.join("registry.json"),
                worktrees: root.join("workspaces"),
            };
            let served = directory.clone();
            let daemon = std::thread::spawn(move || orcxide_daemon::serve(&served, places));
            daemons.lock().expect("lock").push(daemon);
            Ok(())
        }),
    }
}

fn root(name: &str) -> (PathBuf, RuntimeDirectory) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let directory = RuntimeDirectory::new(root.join("runtime"));
    (root, directory)
}

fn since(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.read_entity(view, |this, _| match &this.backend {
        Backend::Daemon(client) => Some(client.since.clone()),
        Backend::Local(_) => None,
    })
}

fn ids(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<u64> {
    cx.read_entity(view, |this, _| {
        this.workspace().tabs.iter().map(|tab| tab.id).collect()
    })
}

#[gpui_kit::test]
fn the_daemon_is_restarted_only_once_agreed_and_the_tabs_come_back(cx: &mut TestAppContext) {
    let (root, directory) = root("restart-window");
    let inside = root.join("inside");
    std::fs::create_dir_all(&inside).expect("directory");
    let daemons = Daemons::default();
    let first = serve(&directory, &root);
    let managed = service(&directory, &root, &daemons);
    let (view, cx) = connected_with(&directory, cx, |_| {});
    view.update(cx, |this, cx| this.set_daemon_service(Some(managed), cx));
    cx.simulate_keystrokes("ctrl-t");
    cx.simulate_input(&format!("cd {}; sleep 60", inside.display()));
    cx.simulate_keystrokes("enter");
    super::wait_until_busy(&view, cx);
    let (tabs, was) = (ids(&view, cx), since(&view, cx));

    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.ask_restart_daemon(window, cx));
        });
        until(cx, "told", |cx| {
            asked(&view, cx).is_some_and(|said| said.contains("(sleep)"))
        });
    };
    ask(cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Restart the terminal service?"), "{said}");
    assert!(said.contains("ended: 2"), "{said}");
    // Return cancels: nothing ends.
    cx.simulate_keystrokes("enter");
    assert_eq!(asked(&view, cx), None);
    assert_eq!(since(&view, cx), was);

    ask(cx);
    press("restart-daemon", cx);
    until(cx, "restarted", |cx| {
        since(&view, cx).is_some_and(|now| Some(now) != was)
    });
    cx.run_until_parked();
    assert!(first.join().expect("join").expect("serve"));
    assert_eq!(ids(&view, cx), tabs);
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));
    assert!(cx.debug_bounds("daemon-said").is_some());
    cx.simulate_input("pwd");
    cx.simulate_keystrokes("enter");
    wait_for(&view, "inside", cx);

    let daemon = daemons.lock().expect("lock").pop().expect("started");
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_window_without_the_daemon_says_so_and_takes_one_up(cx: &mut TestAppContext) {
    let (root, directory) = root("unkept-window");
    let daemons = Daemons::default();
    let (view, cx) = workbench(cx);
    assert!(cx.debug_bounds("daemon-unkept").is_none());
    let managed = service(&directory, &root, &daemons);
    view.update(cx, |this, cx| {
        this.set_daemon_service(Some(managed), cx);
        cx.notify();
    });
    press("daemon-restart", cx);
    until(cx, "asked", |cx| {
        asked(&view, cx).is_some_and(|said| said.contains("Restart the terminal service?"))
    });
    press("restart-daemon", cx);
    until(cx, "connected", |cx| since(&view, cx).is_some());
    cx.run_until_parked();
    assert!(cx.debug_bounds("daemon-unkept").is_none());
    // What the window ran itself stays as it was, and a new terminal is kept by the daemon.
    assert_eq!(shape(&view, cx), (vec![1], 0));
    cx.simulate_keystrokes("ctrl-t");
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.own_sessions_here().len(), 1);
    });

    let daemon = daemons.lock().expect("lock").pop().expect("started");
    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_session_is_ended_from_the_settings_only_once_agreed(cx: &mut TestAppContext) {
    let (root, directory) = root("sessions-window");
    let daemon = serve(&directory, &root);
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let (view, cx) = connected_with(&directory, cx, |workbench| {
        workbench.set_settings_files(Some(files));
    });
    cx.simulate_keystrokes("ctrl-t");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.open_settings_at(Section::Terminal, window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("Manage sessions");
    until(cx, "listed", |cx| {
        cx.debug_bounds("session-kill-1").is_some()
    });
    press("session-kill-1", cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Kill this session?"), "{said}");
    assert!(said.contains("Force-quits term_2."), "{said}");
    cx.simulate_keystrokes("enter");
    assert_eq!(shape(&view, cx), (vec![1, 1], 1));

    press("session-kill-1", cx);
    press("kill-session", cx);
    until(cx, "ended", |cx| shape(&view, cx) == (vec![1], 0));

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_stuck_daemon_leads_to_the_sessions_and_the_tabs_are_named(cx: &mut TestAppContext) {
    let (root, directory) = root("stuck-window");
    let daemon = serve(&directory, &root);
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let (view, cx) = connected_with(&directory, cx, |workbench| {
        workbench.set_settings_files(Some(files));
    });
    // A service that cannot be asked, as one that is stuck: it hangs up on whoever asks.
    let silent = RuntimeDirectory::new(root.join("silent"));
    std::fs::create_dir_all(silent.path()).expect("directory");
    let listener = std::os::unix::net::UnixListener::bind(silent.socket()).expect("socket");
    std::thread::spawn(move || while listener.accept().is_ok() {});
    let managed = service(&silent, &root, &Daemons::default());
    view.update(cx, |this, cx| {
        this.set_daemon_service(Some(managed), cx);
        this.set_stalled(true, cx);
    });
    press("daemon-review", cx);
    until(cx, "listed", |cx| {
        cx.debug_bounds("sessions-restart").is_some()
    });

    press("sessions-restart", cx);
    until(cx, "told", |cx| {
        let untold = tr("What runs in a terminal cannot be told.");
        asked(&view, cx).is_some_and(|said| said.contains(untold))
    });
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("ended: 1"), "{said}");

    stop(&directory, daemon);
    let _ = std::fs::remove_dir_all(&root);
}
