use serde_json::{Value, json};

use super::{CellKind, Frame, Kernel, LiveOutputs, NEW_NOTEBOOK, Notebook, VENV_PYTHON};

/// Members that orcxide does not know, an exact number and an output are in it.
const BOOK: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "a",
   "metadata": {"tags": ["x"]},
   "source": ["# Title\n", "text"]
  },
  {
   "cell_type": "code",
   "execution_count": 3,
   "id": "b",
   "metadata": {},
   "outputs": [{"output_type": "stream", "name": "stdout", "text": ["1\n"]}],
   "source": "print(1)"
  },
  {
   "cell_type": "unknown",
   "kept": 0.10000000000000000001
  }
 ],
 "metadata": {"language_info": {"name": "Python"}, "big": 12345678901234567890123},
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

fn parsed(text: &str) -> Notebook {
    Notebook::parse(text).expect("a notebook")
}

fn unharmed(text: &str) {
    assert!(text.contains("0.10000000000000000001"), "{text}");
    assert!(text.contains("12345678901234567890123"), "{text}");
    assert!(text.contains(r#""metadata": {"tags": ["x"]}"#), "{text}");
}

#[test]
fn cells_are_read_with_their_outputs() {
    let book = parsed(BOOK);
    assert_eq!(book.language, "python");
    assert_eq!(book.cells.len(), 2);
    assert_eq!(book.cells[0].source, "# Title\ntext");
    assert_eq!(book.cells[1].execution_count, Some(3));
    assert_eq!(book.cells[1].outputs[0]["text"], json!(["1\n"]));
    assert!(Notebook::parse("[]").is_err());
    assert!(Notebook::parse("{}").is_err());
    assert_eq!(parsed(NEW_NOTEBOOK).cells.len(), 1);
}

#[test]
fn a_change_leaves_the_rest_of_the_file_as_it_was() {
    let book = parsed(BOOK);
    let changed = book.set_source(1, "a = 1\nb");
    assert_eq!(
        changed,
        BOOK.replace(
            r#""source": "print(1)""#,
            "\"source\": [\n    \"a = 1\\n\",\n    \"b\"\n   ]"
        )
    );
    assert_eq!(book.set_source(1, "print(1)"), BOOK);
    let run = book.set_run(
        1,
        &[json!({"output_type": "stream", "text": "2\n3\n"})],
        Some(4),
    );
    let after = parsed(&run);
    assert_eq!(after.cells[1].execution_count, Some(4));
    assert_eq!(after.cells[1].outputs[0]["text"], json!(["2\n", "3\n"]));
    unharmed(&run);
    // Text has no outputs to keep.
    assert_eq!(book.set_run(0, &[], None), BOOK);
}

#[test]
fn cells_are_added_moved_and_removed_around_what_is_unknown() {
    let book = parsed(BOOK);
    let added = book.insert(1, CellKind::Code);
    let after = parsed(&added);
    assert_eq!(after.cells.len(), 3);
    assert_eq!(after.cells[1].source, "");
    assert!(after.cells[1].id.is_some());
    assert_eq!(after.cells[2], book.cells[1]);
    unharmed(&added);
    let moved = book.move_cell(1, false);
    assert_eq!(parsed(&moved).cells[0], book.cells[1]);
    unharmed(&moved);
    assert_eq!(book.move_cell(0, false), BOOK);
    let deleted = book.delete(1);
    assert_eq!(parsed(&deleted).cells.len(), 1);
    unharmed(&deleted);
    let only = parsed(&deleted).delete(0);
    let only = parsed(&only);
    assert_eq!((only.cells.len(), only.cells[0].kind), (1, CellKind::Code));
}

#[test]
fn kinds_and_outputs_are_changed_only_where_asked() {
    let book = parsed(BOOK);
    let text = parsed(&book.set_kind(1, CellKind::Markdown));
    assert_eq!(text.cells[1].outputs, [] as [Value; 0]);
    assert!(!text.text().contains("execution_count"));
    let code = parsed(&text.set_kind(1, CellKind::Code));
    assert_eq!(code.cells[1].execution_count, None);
    assert!(code.text().contains(r#""outputs": []"#));
    let cleared = book.clear_outputs();
    assert_eq!(parsed(&cleared).cells[1].outputs, [] as [Value; 0]);
    unharmed(&cleared);
    let locked = BOOK.replace(
        r#"{"tags": ["x"]}"#,
        r#"{"editable": false, "deletable": false}"#,
    );
    let locked_book = parsed(&locked);
    assert_eq!(locked_book.set_source(0, "new"), locked);
    assert_eq!(locked_book.delete(0), locked);
}

#[test]
fn an_old_notebook_gets_ids_before_a_run() {
    let old = r#"{"cells":[{"cell_type":"code","metadata":{},"source":[]},
{"cell_type":"code","metadata":{},"source":[]}],"metadata":{},"nbformat":4,"nbformat_minor":4}"#;
    let book = parsed(old);
    assert_eq!(book.key(1), "#1");
    let with = parsed(&book.with_ids());
    assert!(with.cells[0].id.is_some() && with.cells[0].id != with.cells[1].id);
    assert!(with.text().contains(r#""nbformat_minor":5"#));
}

#[test]
fn outputs_of_a_run_are_joined_rewritten_and_cleared() {
    let mut live = LiveOutputs::default();
    let stream = |text: &str| json!({"name": "stdout", "text": text});
    live.apply("stream", &stream("a\n10%\r"));
    live.apply("stream", &stream("100%\n"));
    assert_eq!(live.outputs.len(), 1);
    assert_eq!(live.outputs[0]["text"], "a\n100%\n");
    live.apply(
        "display_data",
        &json!({"data": {"text/plain": "1"}, "transient": {"display_id": "d"}}),
    );
    live.apply(
        "update_display_data",
        &json!({"data": {"text/plain": "2"}, "transient": {"display_id": "d"}}),
    );
    assert_eq!(live.outputs[1]["data"]["text/plain"], "2");
    live.apply("clear_output", &json!({"wait": true}));
    assert_eq!(live.outputs.len(), 2);
    live.apply("stream", &stream("new"));
    assert_eq!(live.outputs.len(), 1);
    live.apply("stream", &stream(&"x".repeat(3 * 1024 * 1024)));
    live.apply("stream", &stream("dropped"));
    live.apply("error", &json!({"ename": "E"}));
    let kinds: Vec<&Value> = live.outputs.iter().map(|o| &o["output_type"]).collect();
    assert_eq!(kinds, ["stream", "stream", "error"]);
}

/// A program in the place of Python that answers as the bridge does.
fn stand_in(folder: &std::path::Path, script: &str) -> String {
    let program = folder.join(".venv").join(VENV_PYTHON);
    std::fs::create_dir_all(program.parent().expect("a folder")).expect("folders");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).expect("a script");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, mode).expect("a mode");
    program.to_string_lossy().into_owned()
}

#[test]
fn a_kernel_is_spoken_with_line_by_line_and_its_end_is_told() {
    let folder = std::env::temp_dir().join(format!("orcxide-kernel-{}", std::process::id()));
    let program = stand_in(
        &folder,
        r#"echo '{"type":"ready"}'
read line
echo '{"type":"stream","content":{"name":"stdout","text":"hi"}}'
echo '{"type":"done","status":"ok","execution_count":1}'
echo gone >&2"#,
    );
    // Writing a script and running it at once can find it still open in another test's child.
    let started = std::iter::repeat_with(|| Kernel::start(&program, &folder))
        .take(100)
        .find(Result::is_ok)
        .expect("started");
    let (mut kernel, frames) = started.expect("a kernel");
    let next = || {
        frames
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("a frame")
    };
    assert_eq!(next(), Frame::Ready);
    kernel.execute("print('hi')");
    assert!(matches!(next(), Frame::Output { of, .. } if of == "stream"));
    assert_eq!(
        next(),
        Frame::Done {
            ok: true,
            count: Some(1)
        }
    );
    assert_eq!(next(), Frame::Exit("gone".to_owned()));
    let _ = std::fs::remove_dir_all(folder);
}
