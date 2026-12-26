use std::fs;

use super::*;
use gpui_kit::Modifiers;

/// A window with a stand-in for Codex that writes down how it is run, and a pane that shares a server.
fn sharing<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (PathBuf, Entity<Workbench>, &'a mut VisualTestContext) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let bin = root.join("bin");
    fs::create_dir_all(&bin).expect("directory");
    let told = root.join("told");
    let (view, cx) = workbench(cx);
    crate::stand_in::write(
        bin.join("codex"),
        &format!("#!/bin/sh\necho \"$*\" >>'{}'\n", told.display()),
    );
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.agent_path = Some(bin.clone().into_os_string());
            this.session_roots = Some(orcxide_core::Roots::under(&root));
            this.set_settings_files(Some(super::super::SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            let pane = this.tab().expect("tab").active;
            this.note_codex_shares(pane, cx);
        });
    });
    cx.run_until_parked();
    (root, view, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn sharing_is_turned_off_only_after_it_was_asked(cx: &mut TestAppContext) {
    let (root, view, cx) = sharing(cx, "codex-fix");
    let told = root.join("told");
    click(cx, "codex-server-fix");
    assert!(cx.read_entity(&view, |this, _| this.confirmation.is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!told.exists(), "cancelling runs nothing");

    click(cx, "codex-server-fix");
    click(cx, "codex-server-off");
    assert_eq!(
        fs::read_to_string(&told).expect("told"),
        "features disable daemon_auto_start\n"
    );
    assert_eq!(cx.debug_bounds("codex-server-banner"), None);
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_warning_is_dismissed_or_turned_off(cx: &mut TestAppContext) {
    let (root, view, cx) = sharing(cx, "codex-never");
    click(cx, "codex-server-never");
    let kept = fs::read_to_string(root.join("config.toml")).expect("settings");
    assert!(kept.contains("codex_shared_server_warning = false"));
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.watch_codex_servers(std::time::Instant::now(), cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("codex-server-banner"), None);
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_server_is_stopped_only_when_that_is_chosen(cx: &mut TestAppContext) {
    let (root, _view, cx) = sharing(cx, "codex-stop");
    click(cx, "codex-server-fix");
    click(cx, "codex-server-stop");
    assert_eq!(
        fs::read_to_string(root.join("told")).expect("told"),
        "features disable daemon_auto_start\napp-server daemon stop\n"
    );
    let _ = fs::remove_dir_all(&root);
}
