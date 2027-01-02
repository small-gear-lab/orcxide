//! The limits of the accounts; and marking several, clearing what is finished and the way back, on two agents set for
//! the test.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};

use orcxide_core::{Bots, ItemChange, ItemStatus, Limit, Marking};

use super::limit_lines;
use crate::status::Status;
use crate::workbench::ShowActivity;
use crate::workbench::tests::{claude_bot, press, workbench};

#[gpui_kit::test]
fn finished_agents_are_cleared_until_they_work_again_and_several_are_marked(
    cx: &mut TestAppContext,
) {
    let (view, cx) = workbench(cx);
    cx.simulate_keystrokes("ctrl-t");
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            let tabs = &mut this.workspaces[this.active].tabs;
            tabs[0].status = Some(Status::Done);
            tabs[0].unread = true;
            tabs[1].status = Some(Status::Waiting);
        });
    });
    let unread = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let tabs = &this.workspaces[this.active].tabs;
            tabs.iter().map(|tab| tab.unread).collect::<Vec<_>>()
        })
    };
    cx.dispatch_action(ShowActivity);
    cx.run_until_parked();
    // "Select rows" picks by kind, and a box picks one.
    let picked = |cx: &VisualTestContext| cx.read_entity(&view, |this, _| this.inbox.picked.len());
    menu_of_button("select-rows", "down down down down enter", cx);
    assert_eq!(picked(cx), 1);
    menu_of_button("select-rows", "down down enter", cx);
    assert_eq!(picked(cx), 0);
    press("activity-pick-0", cx);
    assert_eq!(picked(cx), 1);
    press("activity-pick-0", cx);
    assert_eq!(picked(cx), 0);
    // Ctrl picks one, and shift all from there.
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    for (row, keys) in [
        ("activity-row-0", secondary),
        ("activity-row-1", Modifiers::shift()),
    ] {
        let at = cx.debug_bounds(row).expect("shown").center();
        cx.simulate_click(at, keys);
        cx.run_until_parked();
    }
    press("picked-unread", cx);
    assert_eq!(unread(cx), [true, true]);
    // Only the finished one goes, and its tab stays.
    press("clear-completed", cx);
    assert!(cx.debug_bounds("activity-row-0").is_some());
    assert!(cx.debug_bounds("activity-row-1").is_none());
    assert_eq!(unread(cx), [false, true]);
    press("undo-clear", cx);
    assert!(cx.debug_bounds("activity-row-1").is_some());
    assert_eq!(unread(cx), [true, true]);
    press("clear-completed", cx);
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.workspaces[this.active].tabs.len(), 2);
        let tabs = &this.workspaces[this.active].tabs;
        assert_eq!(tabs.iter().filter(|tab| tab.cleared.is_some()).count(), 1);
    });
    // The way back goes after a while, and what was cleared stays so.
    assert!(cx.debug_bounds("undo-clear").is_some());
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    assert!(cx.debug_bounds("undo-clear").is_none());
    assert!(cx.debug_bounds("activity-row-1").is_none());
}

/// Open the menu of a button and walk it with the keys.
fn menu_of_button(button: &'static str, keys: &str, cx: &mut VisualTestContext) {
    press(button, cx);
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

#[test]
fn limits_are_said_with_the_time_left() {
    let limit = |resets| Limit {
        minutes: 300,
        used_percent: 40.4,
        resets,
    };
    let limits = BTreeMap::from([("claude".to_owned(), vec![limit(Some(7300)), limit(Some(5))])]);
    let lines: Vec<String> = limit_lines(&limits, 100).collect();
    assert_eq!(
        lines,
        [
            "claude 5h 0m: 40% used, resets in 2h 0m",
            "claude 5h 0m: started again"
        ]
    );
}

#[gpui_kit::test]
fn an_item_that_waits_for_the_owner_is_listed_marked_and_cleared(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-activity-items-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = Bots::new(root.join("bots"));
    let bot = store.create("Rex", claude_bot()).expect("bot");
    let change = ItemChange {
        title: Some("pick a colour".to_owned()),
        status: Some(ItemStatus::NeedsYou),
        ..ItemChange::default()
    };
    let at = jiff::Timestamp::now().as_second();
    let items = store.items();
    let number = items.add(&bot.folder, change, None, at).expect("item");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.bots.store = Some(store.clone());
            this.bots.enabled = true;
            this.read_bots();
            let _ = (window, cx);
        });
    });
    cx.dispatch_action(ShowActivity);
    cx.run_until_parked();
    let unread = || {
        let waiting = store.items().waiting(at + 60).expect("read");
        waiting.iter().map(|w| w.unread).collect::<Vec<_>>()
    };
    let row: &'static str = format!("activity-item-{number}").leak();
    assert!(cx.debug_bounds(row).is_some());
    assert_eq!(unread(), [true]);
    press("mark-all-read", cx);
    assert_eq!(unread(), [false]);
    assert!(cx.debug_bounds(row).is_some());
    cx.read_entity(&view, |this, _| assert_eq!(this.inbox.kept_items.len(), 1));
    cx.update(|_, cx| {
        view.update(cx, |this, cx| this.mark_item(number, Marking::Clear, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(row).is_none());
    assert_eq!(unread(), Vec::<bool>::new());
}
