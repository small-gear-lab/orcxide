//! The feature tips: one when the window opens, each once, and what its button does.

use std::path::PathBuf;

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::Tip;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::education::{self, Education};
use crate::workbench::settings::SettingsFiles;
use crate::workbench::{Workbench, bind_keys};

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let bounds = cx.debug_bounds(selector).expect("shown");
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

fn shown(selector: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

/// A window opened with `kept` remembered, by someone who begins, or does not.
fn open<'a>(
    name: &str,
    first: bool,
    kept: &Education,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    education::save(&root.join("education.json"), kept).expect("kept");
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
            this.offer_tours_to(first);
            this.set_education_file(Some(root.join("education.json")), window, cx);
        });
    });
    (view, cx, root)
}

fn seen(tips: &[Tip]) -> Education {
    Education {
        tips_seen: tips.iter().map(|tip| tip.id().to_owned()).collect(),
        ..Education::default()
    }
}

#[gpui_kit::test]
fn a_tip_is_shown_once_and_put_away(cx: &mut TestAppContext) {
    let (_view, cx, root) = open("tip-once", false, &Education::default(), cx);
    assert!(shown("tip-chat-ui-here", cx));
    let kept = education::load(&root.join("education.json"));
    assert!(kept.tips_seen.contains(Tip::ChatUi.id()));
    click("tip-later", cx);
    assert!(!shown("tip-chat-ui-here", cx));
    // One in a run of the window.
    assert!(!shown("tip-bots-teammate", cx));
}

#[gpui_kit::test]
fn the_next_tip_is_taken_by_its_button(cx: &mut TestAppContext) {
    let kept = seen(&[Tip::ChatUi, Tip::Bots, Tip::Skills, Tip::JumpTo]);
    let (_view, cx, root) = open("tip-take", false, &kept, cx);
    assert!(shown("tip-voice-dictation", cx));
    click("tip-take", cx);
    let written = std::fs::read_to_string(root.join("config.toml")).expect("settings");
    assert!(written.contains("enabled = true"), "{written}");
    assert!(!shown("tip-voice-dictation", cx));
}

#[gpui_kit::test]
fn escape_puts_a_tip_away_and_the_first_start_has_none(cx: &mut TestAppContext) {
    let (_view, cx, _root) = open("tip-escape", false, &Education::default(), cx);
    assert!(shown("tip-chat-ui-here", cx));
    cx.simulate_keystrokes("escape");
    assert!(!shown("tip-chat-ui-here", cx));
}

#[gpui_kit::test]
fn no_tip_in_the_run_of_the_first_start(cx: &mut TestAppContext) {
    let (view, cx, _root) = open("tip-first", true, &Education::default(), cx);
    cx.run_until_parked();
    assert!(view.read_with(cx, |this, _| this.guide.tips.open.is_none()));
}
