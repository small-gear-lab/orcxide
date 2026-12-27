//! A commit that a hook stops is shown as a card, and an agent is started on it, at once or through the dialog.

use std::fs;

use gpui_kit::TestAppContext;

use super::super::diff::Act;
use super::super::diff::tests::{git, repository, scratch, window};
use super::wait_for;

#[gpui_kit::test]
fn a_commit_stopped_by_a_hook_is_handed_to_an_agent(cx: &mut TestAppContext) {
    let root = scratch("hooked");
    repository(&root);
    let aside = scratch("hooked-aside");
    // Both of the outputs of a hook are read.
    crate::stand_in::write(
        aside.join("pre-commit"),
        "#!/bin/sh\necho 'husky - pre-commit says no'\nexit 1\n",
    );
    git(
        &root,
        &["config", "core.hooksPath", aside.to_str().expect("path")],
    );
    crate::stand_in::write(
        aside.join("claude"),
        "#!/bin/sh\nfor last; do :; done\nprintf '%s' \"$last\" > \"$(dirname \"$0\")/asked\"\necho started\nsleep 30\n",
    );
    fs::write(root.join("a"), "two\n").expect("write");
    git(&root, &["add", "-A"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(aside.clone().into_os_string());
            this.session_roots = Some(orcxide_core::Roots::under(&aside));
            this.set_message("say-two", window, cx);
            this.act(Act::Commit { amend: false }, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("commit-failure").is_some(), "the card");
    assert!(cx.read(|cx| view.read(cx).diff.problem.is_none()));

    // The dialog shows what the agent is told, and can be left.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.customize_fix(orcxide_core::source_ai::Failed::Commit, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pick-start").is_some(), "the dialog");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("pick-start").is_none());

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.fix_failure(orcxide_core::source_ai::Failed::Commit, window, cx);
        });
    });
    wait_for(&view, "started", cx);
    let asked = fs::read_to_string(aside.join("asked")).expect("asked");
    assert!(asked.starts_with("Fix the failed git commit"), "{asked}");
    assert!(asked.contains("husky - pre-commit says no"), "{asked}");
    assert!(asked.contains("- \"a\" (modified, staged)"), "{asked}");
    assert!(asked.contains("\"say-two\""), "{asked}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&aside);
}
