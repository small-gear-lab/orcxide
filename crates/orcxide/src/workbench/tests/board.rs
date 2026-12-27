//! The workspace board: its search, its columns and what they ask for.

use gpui_kit::{AppContext as _, Modifiers, MouseButton, TestAppContext};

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

#[gpui_kit::test]
fn the_statuses_of_the_board_are_added_renamed_moved_and_removed(cx: &mut TestAppContext) {
    let scratch = Scratch::new("board-statuses", &["login"]);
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
    let written = || std::fs::read_to_string(scratch.root().join("config.toml")).expect("written");
    let click = |id, cx: &mut gpui_kit::VisualTestContext| {
        click_selector(id, cx);
        cx.run_until_parked();
    };

    click("board-gear", cx);
    click("status-add", cx);
    assert!(cx.debug_bounds("column-status-5").is_some());

    click("status-name-status-5", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Blocked");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(written().contains("Blocked"), "{}", written());

    click("status-left-status-5", cx);
    let left = |id, cx: &mut gpui_kit::VisualTestContext| {
        let bounds: gpui_kit::Bounds<gpui_kit::Pixels> = cx.debug_bounds(id).expect("a column");
        bounds.origin.x
    };
    assert!(left("column-status-5", cx) < left("column-completed", cx));

    click("status-appearance-status-5", cx);
    click("status-color-rose", cx);
    click("status-icon-ban", cx);
    let kept = written();
    assert!(kept.contains("rose") && kept.contains("\"ban\""), "{kept}");

    click("board-sync", cx);
    assert!(written().contains("sync_linear_status = true"));

    // The workspaces of a status that is removed go to the column beside it.
    assert!(cx.debug_bounds("board-count-in-progress").is_some());
    click("status-remove-in-progress", cx);
    assert!(cx.debug_bounds("column-in-progress").is_none());
    let details = scratch.projects().list().remove(0).details;
    let moved = details[&scratch.worktree("login")].status;
    assert_eq!(moved, orcxide_core::Status::IN_REVIEW);
}

#[gpui_kit::test]
fn cards_are_picked_together_on_the_board(cx: &mut TestAppContext) {
    let scratch = Scratch::new("board-pick", &["login", "parser"]);
    let (view, cx) = scratch.window(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_board(window, cx));
    });
    cx.run_until_parked();
    let secondary = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    for card in ["board-card-0-1", "board-card-0-2"] {
        let at = cx.debug_bounds(card).expect("a card").center();
        cx.simulate_click(at, secondary);
        cx.run_until_parked();
    }
    let picked = cx.read_entity(&view, super::super::Workbench::picked_workspaces);
    assert_eq!(picked.len(), 2);
}

#[gpui_kit::test]
fn the_board_is_opened_from_the_rail_and_a_profile_without_one_has_no_way_in(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("board-button", &[]);
    let (view, cx) = scratch.window(cx);
    click_selector("rail-board", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("column-todo").is_some());
    click_selector("rail-board", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("column-todo").is_none());
    // Without the list of workspaces the rail has no button for it.
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(cx.debug_bounds("rail-board").is_none());
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();

    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.prefs.board.available = false;
            this.toggle_board(window, cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("column-todo").is_none());
    assert!(cx.debug_bounds("rail-board").is_none());
}

#[gpui_kit::test]
fn a_dragged_workspace_opens_the_board_which_stays_only_when_it_is_let_go_on_it(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("board-drag", &["login"]);
    let (_view, cx) = scratch.window(cx);
    let row = cx.debug_bounds("workspace-0-1").expect("the row").center();
    let beside = gpui_kit::point(row.x + gpui_kit::px(3.), row.y + gpui_kit::px(20.));
    let drag_to = |cx: &mut gpui_kit::VisualTestContext, to| {
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };
    cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
    drag_to(cx, beside);
    drag_to(cx, beside);
    assert!(cx.debug_bounds("column-todo").is_some(), "no preview");
    cx.simulate_mouse_up(beside, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("column-todo").is_none(), "it stayed");

    cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
    drag_to(cx, beside);
    drag_to(cx, beside);
    let column = cx.debug_bounds("column-todo").expect("a column").center();
    drag_to(cx, column);
    cx.simulate_mouse_up(column, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("column-todo").is_some(), "it closed");
    let details = scratch.projects().list().remove(0).details;
    let moved = scratch.worktree("login");
    assert_eq!(details[&moved].status, orcxide_core::Status::TODO);
}
