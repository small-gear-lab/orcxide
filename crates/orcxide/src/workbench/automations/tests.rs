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

fn click(selector: &'static str, cx: &mut VisualTestContext) {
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
    click("automation-runs-0", cx);
    // The newest is first: the missed one, which printed nothing.
    click("automation-past-run-0", cx);
    assert!(cx.debug_bounds("run-output").is_none());
    click("run-back", cx);
    click("automation-past-run-1", cx);
    assert!(cx.debug_bounds("run-output").is_some());
    click("run-back", cx);
    click("runs-back", cx);
    assert!(cx.debug_bounds("automation-runs-0").is_some());
    let _ = std::fs::remove_dir_all(&root);
}
