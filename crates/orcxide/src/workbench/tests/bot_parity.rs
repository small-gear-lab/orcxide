//! The items, the group chat and the right sidebar of a bot.

use gpui_kit::TestAppContext;
use orcxide_core::{ItemChange, ItemQuestion, ItemReply, ItemStatus};

use super::{in_the_home_of_scout, press};
use crate::workbench::side::Side;

fn asking(labels: &[&str]) -> ItemChange {
    ItemChange {
        title: Some("Ship".to_owned()),
        status: Some(ItemStatus::NeedsYou),
        questions: vec![ItemQuestion {
            prompt: "Which day?".to_owned(),
            options: labels
                .iter()
                .map(|label| ItemReply {
                    label: (*label).to_owned(),
                    detail: None,
                })
                .collect(),
            ..ItemQuestion::default()
        }],
        ..ItemChange::default()
    }
}

#[gpui_kit::test]
fn an_item_is_new_until_it_was_listed_and_is_answered_by_a_key(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("item-keys", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    let store = orcxide_core::Bots::new(root.join("bots"));
    let asked = asking(&["Monday", "Friday"]);
    store.items().add("scout", asked, None, 2).expect("added");
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_items(window, cx)));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_side(Side::BotHome, window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("item-new-1").is_some(), "it was not seen");
    press("item-1", cx);
    cx.simulate_keystrokes("2");
    cx.run_until_parked();
    let item = store.items().list().expect("read").remove(0);
    assert!(
        item.events.iter().any(|e| e.text.contains("Friday")),
        "{:?}",
        item.events
    );
    // What is typed and not sent is there when the item is opened again.
    press("item-comment-box", cx);
    cx.simulate_input("half a thought");
    press("item-1", cx);
    press("item-1", cx);
    cx.run_until_parked();
    let kept = std::fs::read_to_string(store.drafts_file()).expect("drafts");
    assert!(kept.contains("half a thought"), "{kept}");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_a_bot_is_connected_to_has_its_own_page(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("connectors-tab", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1600.), gpui_kit::px(2400.)));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_side(Side::BotHome, window, cx));
    });
    cx.run_until_parked();
    press("side-connectors", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("bot-connectors-panel").is_some());
    let _ = std::fs::remove_dir_all(&root);
}
