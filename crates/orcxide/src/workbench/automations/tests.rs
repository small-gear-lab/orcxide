//! The run history, on automations kept for the test.

use std::path::PathBuf;

use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use crate::automations::{Automation, Cause, Ended, Outcome, Run, Store};
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::workbench::{Workbench, bind_keys};

fn scratch() -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-run-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    root
}

pub(super) fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(selector).expect("shown").center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn the_runs_of_an_automation_are_listed_and_one_is_opened(cx: &mut TestAppContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    let root = scratch();
    let store = Store::new(root.clone());
    let automation: Automation = serde_json::from_str(
        r#"{"name":"nightly","schedule":"0 3 * * *","agent":"claude","directory":"/x",
            "prompt":"tidy","precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
    )
    .expect("an automation");
    store
        .change(|all| {
            all.push(automation);
            Ok(())
        })
        .expect("added");
    let done = Run::new(100, Outcome::Started(1), Cause::Scheduled);
    store.record("nightly", done.clone()).expect("recorded");
    store
        .keep_output("nightly", &done.id, "tidied up")
        .expect("kept");
    store
        .finish("nightly", &done.id, Ended::Completed)
        .expect("done");
    let usage = crate::automations::RunUsage {
        tokens: 1200,
        cost: Some("$0.0034".to_owned()),
    };
    let answer = Some("All tidy.".to_owned());
    store
        .report("nightly", &done.id, answer, Some(usage))
        .expect("reported");
    store
        .record("nightly", Run::new(200, Outcome::Missed, Cause::Scheduled))
        .expect("recorded");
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
        view.update(cx, |workbench, cx| {
            workbench.set_automations(store);
            workbench.toggle_automations(window, cx);
        });
    });
    cx.run_until_parked();
    // A press on a row opens its page, with its newest runs, and all of them from there.
    click("automation-row-0", cx);
    assert!(cx.debug_bounds("automation-detail").is_some());
    assert!(cx.debug_bounds("automation-recent-1").is_some());
    click("automation-all-runs", cx);
    // The newest is first: the missed one, which printed nothing.
    click("automation-past-run-0", cx);
    assert!(cx.debug_bounds("run-output").is_none());
    click("run-back", cx);
    // The answer of the agent is its output; what its terminal printed is shown where there is none.
    click("automation-past-run-1", cx);
    assert!(cx.debug_bounds("run-answer").is_some());
    assert!(cx.debug_bounds("run-output").is_none());
    assert!(cx.debug_bounds("run-again").is_some());
    click("run-back", cx);
    click("runs-back", cx);
    assert!(cx.debug_bounds("automation-detail").is_some());
    click("runs-back", cx);
    assert!(cx.debug_bounds("automation-row-0").is_some());
    // The runs of all of them, newest first, narrowed by how they went; one leads to the next.
    click("all-runs", cx);
    assert!(cx.debug_bounds("run-summary").is_some());
    assert!(cx.debug_bounds("run-headings").is_some());
    // The missed one counts as skipped, as in Orca: there is no failed one.
    click("run-filters", cx);
    click("runs-failed", cx);
    assert!(cx.debug_bounds("automation-past-run-0").is_none());
    click("run-filters", cx);
    click("runs-skipped", cx);
    assert!(cx.debug_bounds("automation-past-run-0").is_some());
    assert!(cx.debug_bounds("automation-past-run-1").is_none());
    click("run-filters", cx);
    click("runs-all", cx);
    click("automation-past-run-0", cx);
    click("older-run", cx);
    assert!(cx.debug_bounds("run-answer").is_some());
    click("newer-run", cx);
    assert!(cx.debug_bounds("run-answer").is_none());
    click("run-back", cx);
    click("automation-past-run-1", cx);
    assert!(cx.debug_bounds("run-answer").is_some());
    click("run-back", cx);
    // The runs of all are a tab of the page, and so are the automations.
    assert!(cx.debug_bounds("runs-back").is_none());
    click("automations-tab", cx);
    assert!(cx.debug_bounds("automation-row-0").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

/// A window on the page of the automations kept in `root`.
pub(super) fn on_the_page<'a>(
    root: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (gpui_kit::Entity<Workbench>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.to_owned()),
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
    let store = Store::new(root.to_owned());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_automations(store);
            workbench.toggle_automations(window, cx);
        });
    });
    cx.run_until_parked();
    (view, cx)
}

#[gpui_kit::test]
fn an_automation_is_filtered_paused_and_deleted_only_when_confirmed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-list-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let store = Store::new(root.clone());
    let add = |name: &str| {
        let options = ["--schedule", "0 3 * * *", "--prompt", "tidy"];
        crate::cli::automation::add(&store, &root, name, &options).expect("added");
    };
    add("nightly");
    add("weekly");
    store
        .record("nightly", Run::new(90, Outcome::Missed, Cause::Scheduled))
        .expect("recorded");
    let failed = Outcome::Failed("no such agent".to_owned());
    store
        .record("weekly", Run::new(100, failed, Cause::Scheduled))
        .expect("recorded");
    let (view, cx) = on_the_page(&root, cx);
    assert!(cx.debug_bounds("automation-row-1").is_some());
    // Only the one that failed: a missed run counts as skipped.
    click("automation-filters", cx);
    click("filter-last-run", cx);
    click("last-failed", cx);
    assert!(cx.debug_bounds("automation-row-0").is_some());
    assert!(cx.debug_bounds("automation-row-1").is_none());
    assert!(cx.debug_bounds("chip-last-run").is_some());
    click("clear-filters", cx);
    assert!(cx.debug_bounds("automation-row-1").is_some());
    assert!(cx.debug_bounds("chip-last-run").is_none());
    click("filter-agent", cx);
    click("agent-codex", cx);
    assert!(cx.debug_bounds("automation-row-0").is_none());
    click("agent-all", cx);
    assert!(cx.debug_bounds("automation-row-1").is_some());
    click("filter-status", cx);
    click("status-paused", cx);
    assert!(cx.debug_bounds("automation-row-0").is_none());
    view.update(cx, |this, cx| this.pause_listed("weekly", true, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("automation-row-0").is_some());

    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.ask_listed_deletion("weekly".to_owned(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    ask(cx);
    click("cancel", cx);
    assert_eq!(store.automations().expect("read").len(), 2);
    ask(cx);
    click("delete-automation", cx);
    let left = store.automations().expect("read");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "nightly");
    assert!(
        !store
            .history()
            .expect("history")
            .runs
            .contains_key("weekly")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_run_that_its_check_skipped_says_why(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-skip-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let store = Store::new(root.clone());
    let options = ["--schedule", "0 3 * * *", "--prompt", "tidy"];
    crate::cli::automation::add(&store, &root, "nightly", &options).expect("added");
    let checked = crate::automations::check("echo 'nothing to do' >&2; exit 4", &root, 60);
    let mut run = Run::new(90, Outcome::Skipped, Cause::Scheduled);
    run.why = Some(checked.failure(60));
    run.checked = Some(checked);
    store.record("nightly", run).expect("recorded");
    let (_view, cx) = on_the_page(&root, cx);
    click("all-runs", cx);
    assert!(cx.debug_bounds("automation-past-run-0-detail").is_some());
    click("automation-past-run-0", cx);
    assert!(cx.debug_bounds("run-why").is_some());
    assert!(cx.debug_bounds("run-output").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_arrows_enter_and_escape_work_the_page(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-keys-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let store = Store::new(root.clone());
    for name in ["nightly", "weekly"] {
        let options = ["--schedule", "0 3 * * *", "--prompt", "tidy"];
        crate::cli::automation::add(&store, &root, name, &options).expect("added");
    }
    for at in [90, 100] {
        let failed = Outcome::Failed(format!("no agent {at}"));
        store
            .record("weekly", Run::new(at, failed, Cause::Manual))
            .expect("recorded");
    }
    let (view, cx) = on_the_page(&root, cx);
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, _| {
            let automations = &this.automations;
            let of = automations
                .shown
                .as_ref()
                .and_then(|shown| shown.of.clone());
            (
                of,
                automations
                    .shown
                    .as_ref()
                    .is_some_and(super::runs::Shown::is_opened),
            )
        })
    };
    let keys = |cx: &mut VisualTestContext, keys: &str| {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    };
    let search = view
        .read_with(cx, |this, _| this.automations_search())
        .expect("a search");
    cx.update(|window, cx| {
        let handle = gpui_kit::Focusable::focus_handle(&search, cx);
        window.focus(&handle, cx);
    });
    keys(cx, "down down down up down enter");
    assert_eq!(shown(cx), (Some("weekly".to_owned()), false));
    // The newest of its runs is first; Enter opens the selected one.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| window.focus(&this.overlay_focus, cx));
    });
    keys(cx, "down down enter");
    assert_eq!(shown(cx), (Some("weekly".to_owned()), true));
    // Escape goes back a level at a time, and then leaves the page.
    keys(cx, "escape");
    assert_eq!(shown(cx), (Some("weekly".to_owned()), false));
    keys(cx, "escape");
    assert_eq!(shown(cx), (None, false));
    keys(cx, "escape");
    assert!(cx.debug_bounds("automation-row-0").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn back_and_forward_go_through_the_details_of_a_task(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-history-task-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = on_the_page(&root, cx);
    let go = |cx: &mut VisualTestContext, step: isize| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.go(step, window, cx)));
        cx.run_until_parked();
    };
    let open = |cx: &mut VisualTestContext| {
        view.read_with(cx, |this, _| {
            let open = this.review.open.as_ref();
            open.map(|open| open.target.number)
        })
    };
    let at = root.clone();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            // Nothing is asked of a real `gh`.
            this.gh_program = vec!["false".to_owned()];
            this.toggle_tasks(window, cx);
        });
    });
    cx.run_until_parked();
    for number in [1, 2] {
        let url = format!("https://github.com/o/n/pull/{number}");
        let target = crate::github::item::Target::of(&url).expect("a pull request");
        let at = at.clone();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.open_item(target, at, window, cx));
        });
        cx.run_until_parked();
    }
    assert_eq!(open(cx), Some(2));
    go(cx, -1);
    assert_eq!(open(cx), Some(1));
    go(cx, -1);
    assert_eq!(open(cx), None);
    assert_eq!(
        view.read_with(cx, |this, _| this.shown_overlay()),
        Some("Tasks".to_owned())
    );
    go(cx, 1);
    assert_eq!(open(cx), Some(1));
    // From another page, Back leads to what was open.
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_skills(window, cx)));
    cx.run_until_parked();
    go(cx, -1);
    assert_eq!(open(cx), Some(1));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn back_and_forward_go_through_the_pages_too(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = std::env::temp_dir().join(format!("orcxide-history-view-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let (view, cx) = on_the_page(&root, cx);
    let shown = |cx: &mut VisualTestContext| view.read_with(cx, |this, _| this.shown_overlay());
    let go = |cx: &mut VisualTestContext, step: isize| {
        cx.update(|window, cx| view.update(cx, |this, cx| this.go(step, window, cx)));
        cx.run_until_parked();
    };
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_skills(window, cx)));
    cx.run_until_parked();
    assert_eq!(shown(cx), Some("Skills".to_owned()));
    go(cx, -1);
    assert_eq!(shown(cx), Some("Automations".to_owned()));
    go(cx, 1);
    assert_eq!(shown(cx), Some("Skills".to_owned()));
    // The pages within Automations are places too, as in Orca.
    go(cx, -1);
    let runs = |cx: &mut VisualTestContext| cx.debug_bounds("run-summary").is_some();
    click("all-runs", cx);
    assert!(runs(cx));
    go(cx, -1);
    assert!(!runs(cx));
    go(cx, 1);
    assert!(runs(cx));
    // Going up by hand steps back, and Forward leads there again.
    click("automations-tab", cx);
    assert!(!runs(cx));
    go(cx, 1);
    assert!(runs(cx));
    go(cx, -1);
    go(cx, 1);
    go(cx, 1);
    assert_eq!(shown(cx), Some("Automations".to_owned()));
    go(cx, -1);
    go(cx, 1);
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_automations(window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_skills(window, cx)));
    cx.run_until_parked();
    // A page that is closed is left behind.
    cx.update(|window, cx| view.update(cx, |this, cx| this.toggle_skills(window, cx)));
    cx.run_until_parked();
    assert_eq!(shown(cx), None);
    assert!(!view.read_with(cx, |this, _| this.can_go(-1)));
    go(cx, 1);
    assert_eq!(shown(cx), Some("Skills".to_owned()));
    let _ = std::fs::remove_dir_all(&root);
}
