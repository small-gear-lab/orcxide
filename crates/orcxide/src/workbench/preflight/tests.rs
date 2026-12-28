//! What is said about git and the GitHub CLI.

use std::collections::BTreeSet;

use gpui_kit::TestAppContext;
use orcxide_terminal::SpawnOptions;

use super::super::tests::press;
use super::super::{Workbench, bind_keys};
use super::{Found, Issue, issues};
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::integrations::Client;

#[test]
fn each_thing_that_is_missing_is_named() {
    assert_eq!(issues(true, Some(Client::Connected)), Vec::new());
    assert_eq!(issues(true, None), Vec::new());
    assert_eq!(
        issues(false, Some(Client::NotInstalled)),
        [Issue::Git, Issue::Gh]
    );
    assert_eq!(
        issues(true, Some(Client::NotAuthenticated)),
        [Issue::GhAuth]
    );
}

#[gpui_kit::test]
fn a_nudge_about_github_stays_away_until_a_new_project_of_it_appears(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-preflight-{}", std::process::id()));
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
        working_directory: Some("/".into()),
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
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1200.)));
    let github = |names: &[&str]| -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    };
    let kept = root.join("dismissed");
    view.update(cx, |this, cx| {
        this.sidebar.preflight.file = Some(kept.clone());
        this.sidebar.preflight.found = Found {
            issues: vec![Issue::Git, Issue::GhAuth],
            github: github(&["a"]),
        };
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("preflight-git").is_some());
    assert!(cx.debug_bounds("preflight-gh-auth").is_some());
    // Git cannot be put away.
    assert!(cx.debug_bounds("preflight-dismiss-git").is_none());

    press("preflight-dismiss-gh-auth", cx);
    assert!(cx.debug_bounds("preflight-gh-auth").is_none());
    assert!(cx.debug_bounds("preflight-git").is_some());
    let written = std::fs::read_to_string(&kept).expect("kept");
    assert_eq!(written, r#"{"gh-auth":["a"]}"#);

    view.update(cx, |this, cx| {
        this.sidebar.preflight.found.github = github(&["a", "b"]);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("preflight-gh-auth").is_some());
    let _ = std::fs::remove_dir_all(root);
}
