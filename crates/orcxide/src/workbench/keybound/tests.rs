use std::collections::BTreeMap;

use gpui_kit::{AppContext as _, Focusable as _, TestAppContext};

use super::{MoveTabLeft, ToggleQuickCommands};
use crate::workbench::Overlay;
use crate::workbench::settings::Section;
use crate::workbench::shortcuts::check_keys;
use crate::workbench::tests::workbench;

#[test]
fn the_usual_keys_do_not_get_in_each_others_way() {
    assert_eq!(check_keys(&BTreeMap::new()), Ok(()));
}

#[gpui_kit::test]
fn tabs_menus_and_pages_are_reached_with_keys(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-keybound-{}", std::process::id()));
    let files = crate::workbench::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| view.update(cx, |this, _| this.set_settings_files(Some(files))));
    let tabs = |cx: &gpui_kit::VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let tabs = &workbench.workspace().tabs;
            tabs.iter().map(|tab| tab.id).collect::<Vec<_>>()
        })
    };
    cx.simulate_keystrokes("ctrl-t");
    cx.run_until_parked();
    let before = tabs(cx);
    cx.dispatch_action(MoveTabLeft);
    cx.run_until_parked();
    assert_eq!(tabs(cx), [before[1], before[0]]);

    cx.dispatch_action(ToggleQuickCommands);
    cx.run_until_parked();
    assert!(cx.debug_bounds("quick-menu").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("quick-menu").is_none());

    cx.simulate_keystrokes("ctrl-shift-0");
    cx.update(|window, cx| assert!(view.read(cx).list_focus.is_focused(window)));
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| assert!(!view.read(cx).list_focus.is_focused(window)));

    cx.simulate_keystrokes("ctrl-shift-y");
    cx.run_until_parked();
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.overlay, Some(Overlay::Settings));
        assert_eq!(workbench.settings.section, Section::Plugins);
    });
    cx.update(|window, cx| view.read(cx).overlay_focus.clone().focus(window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| assert!(view.read(cx).overlay_focus.is_focused(window)));
    cx.simulate_keystrokes("ctrl-f");
    cx.update(|window, cx| {
        let search = view.read(cx).settings.search.as_ref().expect("search");
        assert!(search.0.focus_handle(cx).is_focused(window));
    });
}
