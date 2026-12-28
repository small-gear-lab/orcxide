use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use gpui_kit::TestAppContext;

use super::{click_selector, workbench};
use crate::agent_updates::Fetch;

/// A stand-in for `claude` in `home/bin`, whose update does `on_update`.
fn claude(home: &std::path::Path, on_update: &str) {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let script = format!(
        "#!/bin/sh\nhere=$(/usr/bin/dirname \"$0\")\ncase $1 in\n--version) /usr/bin/cat \"$here/version\" 2>/dev/null || echo 1.0.0 ;;\nupdate) {on_update} ;;\nesac\n"
    );
    std::fs::write(bin.join("claude"), script).expect("script");
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(bin.join("claude"), mode).expect("mode");
}

#[gpui_kit::test]
fn an_update_is_counted_read_when_it_fails_and_gone_once_it_lands(cx: &mut TestAppContext) {
    let home = std::env::temp_dir().join(format!("orcxide-cli-bar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    claude(&home, "echo 'no network'; exit 1");
    let (view, cx) = workbench(cx);
    let fetch: Fetch = Arc::new(|url| {
        if url.contains("claude-code-releases") {
            Ok("1.2.0".to_owned())
        } else {
            Err("404".to_owned())
        }
    });
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.look_for_updates_in(home.clone(), fetch);
            workbench.look_for_agent_updates(cx).detach();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-cli-updates").is_some());
    // The card offers it too.
    assert!(cx.debug_bounds("cli-card").is_some());
    click_selector("cli-card-close", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("cli-card").is_none());
    click_selector("status-cli-updates", cx);
    cx.run_until_parked();
    click_selector("cli-update-claude", cx);
    cx.run_until_parked();
    click_selector("cli-failed-claude", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("cli-failure").is_some());
    claude(&home, "echo 1.2.0 >\"$here/version\"");
    click_selector("cli-failure-retry", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("status-cli-updates").is_none());
    assert!(cx.debug_bounds("cli-list").is_none());
    let _ = std::fs::remove_dir_all(&home);
}
