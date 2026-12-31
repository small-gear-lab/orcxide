//! The Composio card of a bot, with a stand-in for Composio and for the keyring.

use std::time::{Duration, Instant};

use gpui_kit::{TestAppContext, VisualTestContext};

use super::{in_the_home_of_scout, press};
use crate::composio::Store;
use crate::mcp_bridge::tests::stand_in;
use crate::workbench::side::Side;

fn until(cx: &mut VisualTestContext, done: impl Fn(&mut VisualTestContext) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < end, "it did not happen");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui_kit::test]
fn the_composio_key_goes_to_the_keyring_and_is_removed_once_what_is_lost_is_named(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("composio-card", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(3600.)));
    let (at, _) = stand_in(|_| {
        (
            "200 OK".to_owned(),
            String::new(),
            r#"{"items":[]}"#.to_owned(),
        )
    });
    let keyring = crate::bot_tool_oauth::tests::keyring(&root);
    let store = Store(keyring.clone());
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.bots.keyring = keyring;
            this.bots.composio_api = at;
            this.toggle_side(Side::BotConnectors, window, cx);
        });
    });
    press("composio-add-key", cx);
    cx.simulate_input("ak_stand-in");
    press("composio-save-key", cx);
    until(cx, |cx| {
        cx.debug_bounds("composio-remove-key-row").is_some()
    });
    assert_eq!(store.key().as_deref(), Some("ak_stand-in"));

    press("composio-remove-key-row", cx);
    assert!(store.key().is_some());
    press("composio-remove-key", cx);
    until(cx, |_| store.key().is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_app_is_disconnected_and_the_key_replaced_only_once_agreed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("composio-apps", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(3600.)));
    let (at, asked) = stand_in(|request| {
        let body = if request
            .line
            .starts_with("GET /api/v3.1/connected_accounts?")
        {
            r#"{"items":[{"id":"ca_1","status":"ACTIVE","toolkit":{"slug":"notion"}}]}"#
        } else {
            r#"{"items":[]}"#
        };
        ("200 OK".to_owned(), String::new(), body.to_owned())
    });
    let keyring = crate::bot_tool_oauth::tests::keyring(&root);
    let store = Store(keyring.clone());
    store.save_key("ak_first").expect("saved");
    let home = orcxide_core::Bots::new(root.join("bots"))
        .get("scout")
        .expect("bot")
        .home;
    let session = crate::composio::Session {
        id: "trs_1".to_owned(),
        url: "https://backend.composio.dev/tool_router/trs_1/mcp".to_owned(),
    };
    store.save_session(&home, &session).expect("saved");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.bots.keyring = keyring;
            this.bots.composio_api = at;
            this.toggle_side(Side::BotConnectors, window, cx);
        });
    });
    let deleted = || {
        let asked = asked.lock().expect("lock");
        asked.iter().any(|one| one.line.starts_with("DELETE "))
    };
    until(cx, |cx| cx.debug_bounds("composio-app-notion").is_some());
    let listed = || {
        let asked = asked.lock().expect("lock");
        asked
            .iter()
            .any(|one| one.line.contains("connected_accounts?"))
    };
    until(cx, |_| listed());
    // The row turns to Connected once the answer is in.
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    press("composio-app-notion", cx);
    assert!(!deleted());
    press("composio-disconnect", cx);
    until(cx, |_| deleted());

    press("composio-change-key", cx);
    cx.simulate_input("ak_second");
    press("composio-save-key", cx);
    assert_eq!(store.key().as_deref(), Some("ak_first"));
    press("composio-replace-key", cx);
    until(cx, |_| store.key().as_deref() == Some("ak_second"));
    let _ = std::fs::remove_dir_all(&root);
}
