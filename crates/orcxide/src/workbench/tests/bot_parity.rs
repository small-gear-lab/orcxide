//! The items, the group chat and the right sidebar of a bot.

use gpui_kit::TestAppContext;

use super::{in_the_home_of_scout, press};
use crate::workbench::side::Side;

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
