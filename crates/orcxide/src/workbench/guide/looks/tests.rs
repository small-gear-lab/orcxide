//! The looks, the import and the language of the first start.

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::Look;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::workbench::settings::SettingsFiles;
use crate::workbench::{Workbench, bind_keys};

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let bounds = cx.debug_bounds(selector).expect("shown");
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

fn open<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workbench>,
    &'a mut VisualTestContext,
    std::path::PathBuf,
) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.clone()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(1600.)));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.agent_path = Some(root.clone().into_os_string());
            this.welcome(root.join("welcomed"), window, cx);
        });
    });
    cx.run_until_parked();
    (view, cx, root)
}

fn settings(root: &std::path::Path) -> String {
    std::fs::read_to_string(root.join("config.toml")).unwrap_or_default()
}

/// Go on to the step of the look.
fn to_the_looks(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.update(|window, cx| view.update(cx, |this, cx| this.guide_continue(window, cx)));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_look_is_worn_at_once_and_given_back_by_set_up_later(cx: &mut TestAppContext) {
    let (view, cx, root) = open("looks", cx);
    to_the_looks(&view, cx);
    let dark = cx.update(|_, cx| {
        use gpui_kit::component::ActiveTheme as _;
        cx.theme().is_dark()
    });
    let (selector, name) = if dark {
        ("look-Dracula", "Dracula")
    } else {
        ("look-One Light", "One Light")
    };
    click(selector, cx);
    assert!(settings(&root).contains(name), "{}", settings(&root));
    view.read_with(cx, |this, _| {
        assert!(this.look_is_chosen(&Look::Terminal(name), dark));
    });
    click("look-orcxide", cx);
    assert!(!settings(&root).contains(name), "{}", settings(&root));
    click(selector, cx);
    cx.update(|window, cx| view.update(cx, |this, cx| this.set_up_later(window, cx)));
    cx.run_until_parked();
    assert!(!settings(&root).contains(name), "{}", settings(&root));
}

#[gpui_kit::test]
fn ghostty_is_offered_and_imported_once_agreed(cx: &mut TestAppContext) {
    let (view, cx, root) = open("looks-ghostty", cx);
    to_the_looks(&view, cx);
    assert!(cx.debug_bounds("guide-ghostty").is_none());
    let file = root.join("ghostty");
    std::fs::write(&file, "font-size = 17\n").expect("config");
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.guide.looks.ghostty = vec![file];
            cx.notify();
        });
    });
    click("guide-ghostty", cx);
    assert!(view.read_with(cx, |this, _| this.confirmation.is_some()));
    assert!(!settings(&root).contains("17"));
    click("apply-import", cx);
    assert!(settings(&root).contains("17"), "{}", settings(&root));
    view.read_with(cx, |this, _| assert!(this.guide.looks.ghostty_imported));
}

#[gpui_kit::test]
fn the_language_is_changed_from_the_first_page(cx: &mut TestAppContext) {
    let (view, cx, root) = open("looks-language", cx);
    assert!(cx.debug_bounds("guide-language").is_some());
    cx.update(|window, cx| view.update(cx, |this, cx| this.choose_language("en", window, cx)));
    assert!(settings(&root).contains("language = \"en\""));
}
