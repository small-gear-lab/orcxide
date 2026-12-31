//! Settings > Integrations, with scripts in the place of `gh` and `glab` and a service on this machine.

use std::path::Path;
use std::time::{Duration, Instant};

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};
use orcxide_core::SecretTools;
use orcxide_terminal::SpawnOptions;

use crate::backend::Backend;
use crate::config::FontConfig;
use crate::github::trackers::Tracker;
use crate::github::trackers::tests::answering;
use crate::integrations;
use crate::workbench::settings::SettingsFiles;
use crate::workbench::{Workbench, bind_keys};

const GH: &str = r#"
case "$*" in
  "auth status") exit 0 ;;
  "api rate_limit") echo '{"resources":{"core":{"limit":5000,"remaining":4999,"reset":0}}}' ;;
  *) exit 1 ;;
esac
"#;

fn wait(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    wait(cx, selector, |cx| cx.debug_bounds(selector).is_some());
    let at = cx.debug_bounds(selector).expect("shown").center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

/// A keyring that keeps the one value it is given in a file beside it.
const KEYRING: &str = r#"#!/bin/sh
here=$(dirname "$0")
case $1 in
    store) cat > "$here/kept" ;;
    lookup) cat "$here/kept" 2>/dev/null || exit 1 ;;
    clear) rm -f "$here/kept" ;;
esac
"#;

fn kept(file: &Path) -> Option<String> {
    let tools = keyring(file.parent().expect("directory"));
    let opened = integrations::open(file, &tools, &[Tracker::Linear]);
    opened.tokens.linear
}

fn keyring(root: &Path) -> SecretTools {
    SecretTools {
        secret_tool: root.join("secret-tool"),
        ..SecretTools::default()
    }
}

#[gpui_kit::test]
fn linear_is_connected_once_it_answers_and_disconnected_once_agreed(cx: &mut TestAppContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-integrations-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    std::fs::write(root.join("gh"), GH).expect("script");
    crate::stand_in::write(root.join("secret-tool"), KEYRING);
    // What an earlier version left in the file.
    std::fs::write(root.join("integrations.json"), r#"{"linear":"lin_old"}"#).expect("file");
    let (url, served) = answering(&[r#"{"data":{"viewer":{"name":"Ann"}}}"#]);
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let file = root.join("integrations.json");
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.prefs.keyring.0 = keyring(&root);
            workbench.set_integrations_file(Some(file.clone()), window, cx);
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.review.variables = vec![("ORCXIDE_LINEAR_API_URL".to_owned(), url.clone())];
        });
    });
    cx.dispatch_action(crate::workbench::ShowSettings);
    click("section-Integrations", cx);
    wait(cx, "the budget", |cx| {
        cx.debug_bounds("budget-gh").is_some()
    });
    // `glab` is not there.
    assert!(cx.debug_bounds("budget-glab").is_none());

    wait(cx, "moved", |_| {
        !std::fs::read_to_string(&file)
            .expect("file")
            .contains("lin_old")
    });
    assert_eq!(kept(&file).as_deref(), Some("lin_old"));
    click("disconnect-Linear", cx);
    assert!(root.join("kept").exists(), "removed unasked");
    click("disconnect", cx);
    wait(cx, "cleared", |_| !file.exists());
    assert!(!root.join("kept").exists(), "left in the keyring");

    click("connect-Linear", cx);
    cx.simulate_input("lin_key");
    click("tracker-save", cx);
    wait(cx, "kept", |_| kept(&file).is_some());
    assert_eq!(kept(&file).as_deref(), Some("lin_key"));
    let written = std::fs::read_to_string(&file).expect("file");
    assert!(!written.contains("lin_key"), "{written}");
    let asked = served.join().expect("served");
    assert!(asked[0].to_lowercase().contains("authorization: lin_key"));

    click("disconnect-Linear", cx);
    assert!(kept(&file).is_some(), "removed unasked");
    click("disconnect", cx);
    wait(cx, "forgotten", |_| !file.exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn one_source_stays_visible_in_tasks(cx: &mut TestAppContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-sources-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let user = root.join("config.toml");
    let files = SettingsFiles {
        user: user.clone(),
        managed: root.join("managed.toml"),
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });
    cx.dispatch_action(crate::workbench::ShowSettings);
    click("section-Tasks", cx);
    for row in [
        "setting-tasks.github",
        "setting-tasks.gitlab",
        "setting-tasks.linear",
        "setting-tasks.jira",
    ] {
        click(row, cx);
    }
    let written = std::fs::read_to_string(&user).expect("written");
    assert!(written.contains("linear = false"), "{written}");
    assert!(!written.contains("jira"), "the last was hidden: {written}");
    view.read_with(cx, |workbench, _| {
        let sources = workbench.settings.integrations.sources;
        assert!(sources.jira && !sources.github);
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_kept_forge_sign_in_and_gitea_address_go_only_once_agreed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-forges-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    std::fs::write(root.join("gh"), GH).expect("script");
    crate::stand_in::write(root.join("secret-tool"), KEYRING);
    let file = root.join("integrations.json");
    let forges = crate::forge_sign_in::file_beside(&file);
    let sign_in = crate::forge_sign_in::Bitbucket {
        access_token: true,
        ..crate::forge_sign_in::Bitbucket::default()
    };
    crate::forge_sign_in::connect(&forges, &keyring(&root), &sign_in, "secret").expect("connect");
    crate::forge_sign_in::save_gitea_url(&forges, Some("https://git.example.org".to_owned()))
        .expect("save");
    let written = std::fs::read_to_string(&forges).expect("file");
    assert!(!written.contains("secret"), "{written}");
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    let files = SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_settings_files(Some(files));
            workbench.prefs.keyring.0 = keyring(&root);
            workbench.set_integrations_file(Some(file.clone()), window, cx);
            workbench.gh_program = vec!["sh".to_owned(), script];
        });
    });
    cx.dispatch_action(crate::workbench::ShowSettings);
    click("section-Integrations", cx);
    click("bitbucket-disconnect", cx);
    assert!(root.join("kept").exists(), "removed unasked");
    click("disconnect", cx);
    wait(cx, "cleared", |_| !root.join("kept").exists());

    // Saving another address forgets the saved one, so it is asked about.
    click("gitea-edit", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("other.example.org");
    click("gitea-save", cx);
    let kept = || crate::forge_sign_in::load(&forges).gitea_url;
    assert_eq!(kept().as_deref(), Some("https://git.example.org"));
    click("replace", cx);
    wait(cx, "replaced", |_| {
        kept().as_deref() == Some("https://other.example.org")
    });
    let _ = std::fs::remove_dir_all(&root);
}
