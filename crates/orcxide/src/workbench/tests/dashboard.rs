//! The Agent Dashboard in a window, with real shells that report as agents do.

use std::path::PathBuf;

use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};

use super::super::Workbench;
use super::workbench;
use crate::config::{DashboardConfig, DashboardMode};

/// A window with the dashboard on, and a second tab whose pane can report.
fn with_dashboard<'a>(
    name: &str,
    mode: DashboardMode,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workbench>,
    &'a mut VisualTestContext,
    PathBuf,
    PathBuf,
) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.status_directory = Some(root.join("status"));
            this.set_dashboard(
                DashboardConfig {
                    enabled: true,
                    mode,
                    show_idle: false,
                },
                cx,
            );
            this.open_shell_tab(window, cx);
        });
    });
    cx.run_until_parked();
    let file = cx.read_entity(&view, |this, _| {
        let tab = this.tab().expect("a tab");
        this.panes[&tab.active].status_file.clone().expect("a file")
    });
    (view, cx, file, root)
}

/// The agent of `file` says `state`, and the window reads it.
fn say(view: &Entity<Workbench>, file: &std::path::Path, state: &str, cx: &mut VisualTestContext) {
    std::fs::write(file, state).expect("status");
    cx.update(|window, cx| view.update(cx, |this, cx| this.read_statuses(window, cx)));
    cx.run_until_parked();
}

fn press(selector: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_drawer_shows_the_agents_by_state_and_goes_to_one(cx: &mut TestAppContext) {
    let (view, cx, file, root) = with_dashboard("drawer", DashboardMode::InWindow, cx);
    assert!(cx.debug_bounds("dashboard-entry").is_some());
    std::fs::write(file.with_extension("last-prompt"), "fix the parser").expect("prompt");
    say(&view, &file, "working", cx);
    assert!(cx.debug_bounds("dashboard-count-Working-1").is_some());
    press("dashboard-entry", cx);
    assert!(cx.debug_bounds("agent-board").is_some());
    assert!(cx.debug_bounds("board-column-Working-1").is_some());
    assert!(cx.debug_bounds("board-column-Attention-0").is_some());
    // The idle lane is hidden unless asked for.
    assert!(cx.debug_bounds("board-column-Idle-0").is_none());

    say(&view, &file, "waiting", cx);
    assert!(cx.debug_bounds("board-column-Attention-1").is_some());

    // To the first tab, so that going to the agent is seen.
    cx.update(|window, cx| view.update(cx, |this, cx| this.show_tab(0, window, cx)));
    cx.run_until_parked();
    press("board-card-0", cx);
    assert!(cx.debug_bounds("board-dialog").is_some());
    assert!(cx.debug_bounds("board-preview").is_some());
    press("board-reveal", cx);
    assert!(cx.debug_bounds("agent-board").is_none());
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.workspace().current, 1);
        assert!(!this.tab().expect("a tab").unread);
    });
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn escape_closes_the_dialog_and_then_the_drawer(cx: &mut TestAppContext) {
    let (view, cx, file, root) = with_dashboard("escape", DashboardMode::InWindow, cx);
    say(&view, &file, "done", cx);
    press("dashboard-entry", cx);
    press("board-card-0", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("board-dialog").is_none());
    assert!(cx.debug_bounds("agent-board").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("agent-board").is_none());

    // Turned off, there is neither the entry nor the drawer.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.set_dashboard(DashboardConfig::default(), cx);
            this.toggle_dashboard(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("dashboard-entry").is_none());
    assert!(cx.debug_bounds("agent-board").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn the_board_is_searched(cx: &mut TestAppContext) {
    let (view, cx, file, root) = with_dashboard("dashboard-search", DashboardMode::InWindow, cx);
    std::fs::write(file.with_extension("last-prompt"), "fix the parser").expect("prompt");
    say(&view, &file, "working", cx);
    press("dashboard-entry", cx);
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    cx.simulate_input("nothing");
    cx.run_until_parked();
    assert!(cx.debug_bounds("board-column-Working-0").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("parser");
    cx.run_until_parked();
    assert!(cx.debug_bounds("board-column-Working-1").is_some());
    let _ = std::fs::remove_dir_all(root);
}

#[gpui_kit::test]
fn the_dashboard_of_its_own_window_goes_to_the_agent(cx: &mut TestAppContext) {
    let (view, cx, file, root) = with_dashboard("popout", DashboardMode::Popout, cx);
    say(&view, &file, "working", cx);
    cx.update(|window, cx| view.update(cx, |this, cx| this.show_tab(0, window, cx)));
    press("dashboard-entry", cx);
    let popout = cx.read_entity(&view, |this, _| this.dashboard_popout());
    let popout = popout.expect("a second window");
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    // Pressing the entry again shows the window that is there.
    press("dashboard-entry", cx);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 2);
    {
        let mut board = VisualTestContext::from_window(popout, cx);
        board.run_until_parked();
        press("board-card-0", &mut board);
        press("board-reveal", &mut board);
    }
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| assert_eq!(this.workspace().current, 1));
    // It goes with the setting.
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.set_dashboard(DashboardConfig::default(), cx);
        });
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    let _ = std::fs::remove_dir_all(root);
}
