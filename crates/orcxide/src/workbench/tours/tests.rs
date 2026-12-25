//! The contextual tours: who sees them, that each is shown once, and where they stay away.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::Tour;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::education;
use crate::workbench::{Overlay, Workbench, bind_keys};

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if let Some(bounds) = cx.debug_bounds(selector) {
            cx.simulate_click(bounds.center(), Modifiers::default());
            cx.run_until_parked();
            return;
        }
        assert!(Instant::now() < deadline, "never shown: {selector}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Draw the frames that the measuring of the targets asks for.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn shown(selector: &'static str, cx: &mut VisualTestContext) -> bool {
    settle(cx);
    cx.debug_bounds(selector).is_some()
}

/// A window for someone who begins, or does not.
fn open<'a>(
    name: &str,
    first: bool,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext, PathBuf) {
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
            this.gh_program = vec!["false".to_owned()];
            this.glab_program = vec!["false".to_owned()];
            this.offer_tours_to(first);
            this.set_education_file(Some(root.join("education.json")), window, cx);
        });
    });
    (view, cx, root)
}

fn show(view: &Entity<Workbench>, overlay: Option<Overlay>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.overlay = overlay;
            cx.notify();
        });
    });
}

#[gpui_kit::test]
fn a_tour_of_the_board_is_walked_through_once(cx: &mut TestAppContext) {
    let (view, cx, root) = open("tour-board", true, cx);
    assert!(!shown("tour", cx));
    show(&view, Some(Overlay::Board), cx);
    assert!(shown("tour-workspace-board-0", cx));
    click("tour-next", cx);
    assert!(shown("tour-workspace-board-1", cx));
    click("tour-back", cx);
    assert!(shown("tour-workspace-board-0", cx));
    click("tour-next", cx);
    click("tour-next", cx);
    assert!(!shown("tour-workspace-board-1", cx));
    let kept = education::load(&root.join("education.json"));
    assert!(kept.tours_seen.contains(Tour::Board.id()));
    show(&view, None, cx);
    show(&view, Some(Overlay::Board), cx);
    assert!(!shown("tour-workspace-board-0", cx));
}

#[gpui_kit::test]
fn one_tour_in_a_run_and_it_leaves_with_its_surface(cx: &mut TestAppContext) {
    let (view, cx, root) = open("tour-one", true, cx);
    show(&view, Some(Overlay::Board), cx);
    assert!(shown("tour-workspace-board-0", cx));
    show(&view, None, cx);
    assert!(!shown("tour-workspace-board-0", cx));
    show(&view, Some(Overlay::Automations), cx);
    assert!(!shown("tour-automations-0", cx));
    let kept = education::load(&root.join("education.json"));
    assert!(!kept.tours_seen.contains(Tour::Automations.id()));
}

#[gpui_kit::test]
fn a_tour_is_skipped_with_its_cross(cx: &mut TestAppContext) {
    let (view, cx, _root) = open("tour-skip", true, cx);
    show(&view, Some(Overlay::Board), cx);
    click("tour-close", cx);
    assert!(!shown("tour-workspace-board-0", cx));
}

#[gpui_kit::test]
fn those_who_did_not_begin_with_the_first_start_see_no_tour(cx: &mut TestAppContext) {
    let (view, cx, root) = open("tour-none", false, cx);
    show(&view, Some(Overlay::Board), cx);
    assert!(!shown("tour-workspace-board-0", cx));
    let kept = education::load(&root.join("education.json"));
    assert_eq!(kept.tours_offered, Some(false));
}

#[gpui_kit::test]
fn no_tour_speaks_over_what_is_asked(cx: &mut TestAppContext) {
    let (view, cx, _root) = open("tour-asked", true, cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.overlay = Some(Overlay::Board);
            this.ask_repository(window, cx);
        });
    });
    assert!(!shown("tour-workspace-board-0", cx));
}
