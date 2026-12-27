//! The workspace board: its search, its columns and what they ask for.

use gpui_kit::{Modifiers, MouseButton, TestAppContext};

use super::click_selector;
use super::sidebar::Scratch;

#[gpui_kit::test]
fn the_board_is_searched_and_a_column_asks_for_a_workspace_of_its_status(cx: &mut TestAppContext) {
    let scratch = Scratch::new("board", &["login", "parser"]);
    let (view, cx) = scratch.window(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_board(window, cx));
    });
    cx.run_until_parked();
    // The primary checkout and the two worktrees, all in progress.
    for card in ["board-card-0-0", "board-card-0-1", "board-card-0-2"] {
        assert!(cx.debug_bounds(card).is_some(), "{card}");
    }

    click_selector("board-search", cx);
    cx.simulate_input("pars");
    cx.run_until_parked();
    assert!(cx.debug_bounds("board-card-0-2").is_some());
    assert!(cx.debug_bounds("board-card-0-1").is_none());
    // Escape empties the search first, and then closes the board.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("board-card-0-1").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("column-todo").is_none());

    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_board(window, cx));
    });
    cx.run_until_parked();
    click_selector("board-new-in-review", cx);
    cx.run_until_parked();
    cx.simulate_input("reviewed");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let details = scratch.projects().list().remove(0).details;
    let made = scratch.root().join("workspaces/repo/reviewed");
    assert_eq!(details[&made].status, orcxide_core::Status::IN_REVIEW);
}

#[gpui_kit::test]
fn the_columns_of_the_board_are_widened_together_and_stay_so(cx: &mut TestAppContext) {
    let scratch = Scratch::new("board-width", &[]);
    let (view, cx) = scratch.window(cx);
    let settings = crate::workbench::SettingsFiles {
        user: scratch.root().join("config.toml"),
        managed: scratch.root().join("managed.toml"),
    };
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_settings_files(Some(settings));
            this.toggle_board(window, cx);
        });
    });
    cx.run_until_parked();
    let width = |cx: &mut gpui_kit::VisualTestContext, id| {
        let bounds: gpui_kit::Bounds<gpui_kit::Pixels> = cx.debug_bounds(id).expect("a column");
        bounds.size.width
    };
    assert_eq!(width(cx, "column-todo"), gpui_kit::px(308.));

    let edge = cx
        .debug_bounds("board-resize-todo")
        .expect("an edge")
        .center();
    let to = gpui_kit::point(edge.x + gpui_kit::px(40.), edge.y);
    cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
    // The first move takes hold of the edge, the next one drags it.
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let widened = width(cx, "column-todo");
    assert!(widened > gpui_kit::px(330.), "{widened:?}");
    assert_eq!(width(cx, "column-completed"), widened);
    let written = std::fs::read_to_string(scratch.root().join("config.toml")).expect("written");
    assert!(written.contains("column_width"), "{written}");
}
