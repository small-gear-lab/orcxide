use gpui_kit::TestAppContext;

use super::{DAY, Found, GIGABYTE, Kind, Ledger, Notice, WEEK, almost_full};
use crate::workbench::tests::workbench;

#[test]
fn a_warning_comes_back_no_sooner_than_it_should() {
    assert!(almost_full((9 * GIGABYTE, 1000 * GIGABYTE)));
    assert!(!almost_full((11 * GIGABYTE, 1000 * GIGABYTE)));
    // A small disk: 5% of it.
    assert!(!almost_full((6 * GIGABYTE, 100 * GIGABYTE)));

    let mut ledger = Ledger::default();
    let disk = Kind::DiskAlmostFull;
    assert!(ledger.may_show(disk, 0, true));
    assert!(!ledger.may_show(Kind::HiddenBrowserTabs, 0, true));
    ledger.shown(Kind::LargeChatHistory, 0);
    // One a day, and the history once.
    assert!(!ledger.may_show(disk, DAY - 1, false));
    assert!(ledger.may_show(disk, DAY, false));
    assert!(!ledger.may_show(Kind::LargeChatHistory, 10 * WEEK, false));
    ledger.shown(Kind::HiddenBrowserTabs, DAY);
    assert!(!ledger.may_show(Kind::HiddenBrowserTabs, DAY + WEEK - 1, false));
    assert!(ledger.may_show(Kind::HiddenBrowserTabs, DAY + WEEK, false));
    ledger.snooze(disk, 2 * DAY);
    assert!(!ledger.may_show(disk, 3 * DAY - 1, false));
    assert!(ledger.may_show(disk, 3 * DAY, false));
}

#[gpui_kit::test]
fn a_full_disk_is_said_once_and_can_be_turned_off(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let full = || Found {
        disk: Some((GIGABYTE, 100 * GIGABYTE)),
        history: None,
    };
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.notifications.warnings.disk_almost_full = false;
            this.offer(full(), cx);
            assert_eq!(this.notices.shown, None);
            this.notifications.warnings.disk_almost_full = true;
            this.offer(full(), cx);
            assert_eq!(this.notices.shown, Some(Notice::Disk { free: GIGABYTE }));
        });
    });
    cx.run_until_parked();
    let close = cx.debug_bounds("notice-close").expect("shown").center();
    cx.simulate_click(close, gpui_kit::Modifiers::default());
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.offer(full(), cx);
            assert_eq!(this.notices.shown, None);
        });
    });
}
