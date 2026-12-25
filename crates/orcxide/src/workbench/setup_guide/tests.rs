//! The setup guide: what it counts as done, and what its buttons and its row of the sidebar do.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::Step;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::education;
use crate::workbench::settings::SettingsFiles;
use crate::workbench::{Overlay, Workbench, bind_keys};

fn wait(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    wait(cx, selector, |cx| cx.debug_bounds(selector).is_some());
    let at = cx.debug_bounds(selector).expect("shown").center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn shown(selector: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

/// A window whose guidance is kept in a directory of its own, with stand-ins in the place of `gh` and `glab`.
fn open<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (
    gpui_kit::Entity<Workbench>,
    &'a mut VisualTestContext,
    PathBuf,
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
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(SettingsFiles {
                user: root.join("config.toml"),
                managed: root.join("managed.toml"),
            }));
            this.gh_program = vec!["false".to_owned()];
            this.glab_program = vec!["false".to_owned()];
            this.set_education_file(Some(root.join("education.json")), window, cx);
        });
    });
    wait(cx, "the clients answered", |cx| {
        view.read_with(cx, |this, _| this.task_source_connected().is_some())
    });
    (view, cx, root)
}

fn done(view: &gpui_kit::Entity<Workbench>, step: Step, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |this, _| this.step_done(step))
}

fn kept(root: &Path) -> education::Education {
    education::load(&root.join("education.json"))
}

#[gpui_kit::test]
fn the_row_of_the_sidebar_opens_the_guide_and_stays_hidden_once_hidden(cx: &mut TestAppContext) {
    let (view, cx, root) = open("guide-row", cx);
    click("checklist", cx);
    assert!(shown("setup-guide", cx));
    // The first that is left, of those of the setup.
    assert!(shown("setup-detail-default-agent", cx) || shown("setup-detail-notifications", cx));
    click("setup-step-browser", cx);
    assert!(shown("setup-detail-browser", cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!shown("setup-guide", cx));
    click("checklist-hide", cx);
    assert!(!shown("checklist", cx));
    assert!(!shown("setup-guide", cx));
    assert!(kept(&root).checklist_hidden);
    // It can still be opened, as from the help menu, without the button that hides.
    cx.update(|window, cx| view.update(cx, |this, cx| this.show_setup_guide(None, window, cx)));
    assert!(shown("setup-guide", cx));
    assert!(!shown("setup-hide", cx));
    click("setup-close", cx);
    assert!(!shown("setup-guide", cx));
}

#[gpui_kit::test]
fn what_is_done_in_the_guide_is_counted(cx: &mut TestAppContext) {
    let (view, cx, root) = open("guide-steps", cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.notifications.enabled = false;
            this.show_setup_guide(Some(Step::Notifications), window, cx);
        });
    });
    assert!(!done(&view, Step::Notifications, cx));
    click("setup-notify", cx);
    assert!(done(&view, Step::Notifications, cx));
    assert!(shown("setup-done", cx));
    let written = std::fs::read_to_string(root.join("config.toml")).expect("settings");
    assert!(written.contains("agent_task_complete = true"), "{written}");
    assert!(shown("setup-guide", cx));

    assert!(!done(&view, Step::TwoRepositories, cx));
    click("setup-step-add-two-repos", cx);
    click("setup-add-project", cx);
    assert!(view.read_with(cx, |this, _| this.sidebar.field.is_some()));
    assert!(!shown("setup-guide", cx));
    cx.simulate_keystrokes("escape");

    assert!(!done(&view, Step::Browser, cx));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.show_setup_guide(Some(Step::Browser), window, cx);
        });
    });
    click("setup-browser", cx);
    assert!(done(&view, Step::Browser, cx));
    assert!(kept(&root).browser_used);
    cx.update(|_, cx| {
        view.update(cx, |this, _| {
            assert_eq!(this.overlay, Some(Overlay::Browser));
        });
    });
}
