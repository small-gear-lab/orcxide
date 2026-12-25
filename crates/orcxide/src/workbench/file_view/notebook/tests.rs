//! The notebook view, with a program in the place of Python: a `.venv` beside the notebook, which no machine of
//! whoever runs the tests has a part in.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::{asked, bind_keys, click_selector};
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::workbench::Workbench;

const BOOK: &str = r##"{
 "cells": [
  {"cell_type": "markdown", "id": "a", "metadata": {}, "source": ["# Title"]},
  {"cell_type": "code", "execution_count": null, "id": "b", "metadata": {}, "outputs": [], "source": ["1"]},
  {"cell_type": "code", "execution_count": 7, "id": "c", "metadata": {}, "outputs": [
    {"output_type": "stream", "name": "stdout", "text": ["old\n"]}], "source": ["2"]}
 ],
 "metadata": {},
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

/// It answers as the probe of a Python and as the bridge of a kernel do, and notes that it was run.
const PYTHON: &str = r#"#!/bin/sh
case "$2" in
*python_version*) echo ran >> "$0.probes"; echo "$0"; echo 3.99.0; exit;;
esac
if [ -e "$0.missing" ]; then echo '{"type":"missing","externallyManaged":false}'; exit; fi
echo '{"type":"ready"}'
n=0
while read -r line; do
  n=$((n+1))
  case "$line" in *hang*) read -r line; echo '{"type":"done","status":"error","execution_count":'$n'}'; continue;; esac
  printf '%s\n' '{"type":"stream","content":{"name":"stdout","text":"said by the stand-in\n"}}'
  echo '{"type":"done","status":"ok","execution_count":'$n'}'
done
"#;

struct Place {
    root: PathBuf,
    file: PathBuf,
    python: PathBuf,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn place(name: &str) -> Place {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".venv/bin")).expect("directories");
    let python = root.join(".venv/bin/python");
    crate::stand_in::write(&python, PYTHON);
    let file = root.join("book.ipynb");
    std::fs::write(&file, BOOK).expect("write");
    Place { root, file, python }
}

fn opened<'a>(
    place: &Place,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(place.root.clone()),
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
            workbench.view_file(&place.file, window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    (view, cx)
}

fn text(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    cx.read_entity(view, Workbench::notebook_text)
}

/// The kernel speaks from threads of its own.
fn until(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&Workbench, &gpui_kit::App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        if cx.read_entity(view, &done) {
            break;
        }
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
    cx.refresh().expect("drawn");
}

fn probes(python: &Path) -> bool {
    python.with_extension("probes").exists()
}

#[gpui_kit::test]
fn a_cell_is_edited_moved_and_saved_without_losing_the_rest(cx: &mut TestAppContext) {
    let place = place("nb-edit");
    let (view, cx) = opened(&place, cx);
    assert_eq!(text(&view, cx), BOOK);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_in_cell(1, "x = ", window, cx);
        });
    });
    cx.run_until_parked();
    assert!(
        text(&view, cx).contains(r#""x = 1""#),
        "{}",
        text(&view, cx)
    );
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let saved = std::fs::read_to_string(&place.file).expect("read");
    assert!(
        saved.contains(r#""x = 1""#) && saved.contains(r#""old\n""#),
        "{saved}"
    );

    cx.refresh().expect("drawn");
    click_selector("cell-up-2", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    let moved = text(&view, cx);
    assert!(
        moved.find(r#""id": "c""#) < moved.find(r#""id": "b""#),
        "{moved}"
    );
    click_selector("cell-delete-1", cx);
    cx.run_until_parked();
    assert!(!text(&view, cx).contains(r#""old\n""#));
    // Nothing is written until it is saved.
    assert_eq!(std::fs::read_to_string(&place.file).expect("read"), saved);
}

#[gpui_kit::test]
fn nothing_runs_until_the_notebook_is_trusted_and_outputs_are_kept(cx: &mut TestAppContext) {
    let place = place("nb-run");
    let (view, cx) = opened(&place, cx);
    click_selector("run-cell-1", cx);
    cx.run_until_parked();
    let question = asked(&view, cx).expect("asked");
    assert!(question.starts_with("Run Notebook Code?"), "{question}");
    assert!(
        !probes(&place.python),
        "a program of the folder ran unasked"
    );
    // Cancel comes first.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!probes(&place.python));
    assert_eq!(text(&view, cx), BOOK);

    cx.refresh().expect("drawn");
    click_selector("run-cell-1", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("run-cell", cx);
    until(&view, cx, "no output", |workbench, cx| {
        workbench.notebook_text(cx).contains("said by the stand-in")
    });
    assert!(text(&view, cx).contains(r#""execution_count": 1"#));
    // The other cell keeps what it had, and the file is as it was until it is saved.
    assert!(text(&view, cx).contains(r#""old\n""#));
    assert_eq!(std::fs::read_to_string(&place.file).expect("read"), BOOK);

    // The next run asks no more.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.run_shown_notebook(window, cx));
    });
    assert!(asked(&view, cx).is_none());
    until(&view, cx, "not all ran", |workbench, cx| {
        !workbench.notebook_text(cx).contains(r#""old\n""#) && !workbench.kernel_state().0
    });
}

#[gpui_kit::test]
fn what_another_program_writes_is_shown_and_typed_cells_are_not_replaced(cx: &mut TestAppContext) {
    let place = place("nb-outside");
    let (view, cx) = opened(&place, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_in_cell(1, "mine ", window, cx);
        });
    });
    cx.run_until_parked();
    std::fs::write(&place.file, BOOK.replace("# Title", "# Theirs")).expect("write");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let disk = std::fs::read_to_string(&place.file).expect("read");
    assert!(
        disk.contains("# Theirs") && !disk.contains("mine"),
        "{disk}"
    );
    assert!(text(&view, cx).contains("mine "));
}

#[gpui_kit::test]
fn a_python_without_ipykernel_is_offered_to_get_it(cx: &mut TestAppContext) {
    let place = place("nb-missing");
    std::fs::write(place.python.with_extension("missing"), "").expect("write");
    let (view, cx) = opened(&place, cx);
    click_selector("run-cell-1", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("run-cell", cx);
    until(&view, cx, "no offer", |workbench, _| {
        workbench.kernel_state().2.is_some()
    });
    assert!(cx.debug_bounds("notebook-setup").is_some());
    assert_eq!(text(&view, cx), BOOK);
}

#[gpui_kit::test]
fn a_cell_is_interrupted_the_kernel_restarted_and_outputs_cleared(cx: &mut TestAppContext) {
    let place = place("nb-stop");
    let (view, cx) = opened(&place, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.type_in_cell(1, "hang ", window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("run-cell-1", cx);
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    click_selector("run-cell", cx);
    until(&view, cx, "no kernel", |workbench, _| {
        let (busy, ready, _) = workbench.kernel_state();
        busy && ready
    });
    click_selector("notebook-interrupt", cx);
    until(&view, cx, "not interrupted", |workbench, _| {
        !workbench.kernel_state().0
    });

    click_selector("notebook-restart", cx);
    until(&view, cx, "no kernel again", |workbench, _| {
        workbench.kernel_state().1
    });

    click_selector("notebook-clear", cx);
    cx.run_until_parked();
    let cleared = text(&view, cx);
    assert!(!cleared.contains(r#""old\n""#), "{cleared}");
    assert!(!cleared.contains(r#""execution_count": 7"#), "{cleared}");
}
