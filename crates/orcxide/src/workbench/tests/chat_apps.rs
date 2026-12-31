//! The chat apps of a bot, with a stand-in for the app and for the keyring.

use std::time::{Duration, Instant};

use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::{in_the_home_of_scout, press};
use crate::chat_apps::{App, Connections};
use crate::mcp_bridge::tests::stand_in;
use crate::workbench::Workbench;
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

fn connections(view: &Entity<Workbench>, cx: &VisualTestContext) -> Connections {
    cx.read(|cx| view.read(cx).chat_connections().expect("bots"))
}

#[gpui_kit::test]
fn telegram_is_connected_with_a_token_and_removed_only_once_what_is_lost_is_named(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("telegram-card", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let (at, asked) = stand_in(|request| {
        let body = if request.line.contains("/getMe ") {
            r#"{"ok":true,"result":{"id":9,"username":"scout_bot"}}"#
        } else if request.line.contains("/getWebhookInfo ") {
            r#"{"ok":true,"result":{"url":"https://example.com/hook"}}"#
        } else {
            r#"{"ok":true,"result":true}"#
        };
        ("200 OK".to_owned(), String::new(), body.to_owned())
    });
    let keyring = crate::bot_tool_oauth::tests::keyring(&root);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.bots.keyring = keyring;
            this.bots.telegram_api = at;
            this.toggle_side(Side::BotConnectors, window, cx);
        });
    });
    press("telegram-setup", cx);
    cx.simulate_input("9:stand-in_token");
    press("telegram-connect", cx);
    until(cx, |cx| cx.debug_bounds("telegram-webhook").is_some());
    let kept = connections(&view, cx);
    assert!(kept.list().is_empty(), "asked before the webhook goes");
    let deleted = || {
        let asked = asked.lock().expect("lock");
        asked.iter().any(|one| one.line.contains("/deleteWebhook "))
    };
    assert!(!deleted());
    press("telegram-webhook", cx);
    until(cx, |cx| cx.debug_bounds("telegram-code").is_some());
    assert!(deleted());
    let connection = kept.of("scout", App::Telegram).expect("connected");
    assert_eq!(connection.handle, "scout_bot");
    assert!(connection.owner.is_none() && connection.code.is_some());
    let home = orcxide_core::Bots::new(root.join("bots"))
        .get("scout")
        .expect("bot")
        .home;
    assert_eq!(
        kept.token(App::Telegram, &home).expect("in the keyring"),
        "9:stand-in_token"
    );
    let file = std::fs::read_to_string(root.join("bots.chat-apps.json")).expect("kept");
    assert!(!file.contains("stand-in_token"), "{file}");

    press("telegram-remove-row", cx);
    assert!(
        kept.of("scout", App::Telegram).is_some(),
        "it is asked first"
    );
    press("telegram-remove", cx);
    until(cx, |_| kept.of("scout", App::Telegram).is_none());
    assert!(kept.token(App::Telegram, &home).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_feishu_app_is_connected_by_hand_claimed_later_and_removed_once_agreed(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (view, cx, root) = in_the_home_of_scout("lark-card", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(3000.)));
    let (at, _) = stand_in(|request| {
        let body = if request.line.contains("/oauth/v1/app/registration ") {
            r#"{"device_code":"d","verification_uri_complete":"https://example.com/q"}"#
        } else if request.line.contains("/tenant_access_token/") {
            r#"{"code":0,"tenant_access_token":"t","expire":7200}"#
        } else {
            r#"{"code":0,"bot":{"open_id":"ou_bot","app_name":"Scout"}}"#
        };
        ("200 OK".to_owned(), String::new(), body.to_owned())
    });
    let keyring = crate::bot_tool_oauth::tests::keyring(&root);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.bots.keyring = keyring;
            this.bots.lark.accounts.feishu.clone_from(&at);
            this.bots.lark.api = Some(at);
            this.toggle_side(Side::BotConnectors, window, cx);
        });
    });
    press("lark-scan-feishu", cx);
    until(cx, |cx| cx.debug_bounds("lark-qr").is_some());
    press("lark-manual", cx);
    cx.simulate_input("cli_0123456789abcdef");
    cx.update(gpui_kit::Window::focus_next);
    cx.simulate_input("app-secret");
    press("lark-connect", cx);
    until(cx, |cx| cx.debug_bounds("lark-code").is_some());
    let kept = connections(&view, cx);
    let connection = kept.of("scout", App::Lark).expect("connected");
    assert_eq!(connection.region.as_deref(), Some("feishu"));
    assert_eq!(connection.open_id.as_deref(), Some("ou_bot"));
    let file = std::fs::read_to_string(root.join("bots.chat-apps.json")).expect("kept");
    assert!(!file.contains("app-secret"), "{file}");

    press("lark-remove-row", cx);
    assert!(kept.of("scout", App::Lark).is_some(), "it is asked first");
    press("lark-remove", cx);
    until(cx, |_| kept.of("scout", App::Lark).is_none());
    let _ = std::fs::remove_dir_all(&root);
}
