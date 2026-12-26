//! Marking several, clearing what is finished and the way back, on two agents set for the test.

use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};

use crate::status::Status;
use crate::workbench::ShowActivity;
use crate::workbench::tests::{press, workbench};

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
        assert_eq!(this.inbox.cleared.len(), 1);
    });
}
