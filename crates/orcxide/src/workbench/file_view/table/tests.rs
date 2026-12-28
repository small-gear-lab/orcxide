use std::path::{Path, PathBuf};

use gpui_kit::{
    ClipboardItem, Entity, Modifiers, MouseButton, MouseDownEvent, TestAppContext,
    VisualTestContext,
};

use super::{Id, Workbench, is_web_address};
use crate::workbench::tests::{click_selector, workbench};

/// A file of its own in a directory of its own, shown as a table.
fn shown<'a>(
    name: &str,
    text: &str,
    cx: &'a mut TestAppContext,
) -> (PathBuf, Entity<Workbench>, Id, &'a mut VisualTestContext) {
    let directory = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("directory");
    let file = directory.join("table.csv");
    std::fs::write(&file, text).expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(&file, window, cx));
    });
    cx.run_until_parked();
    let id = view.read_with(cx, |workbench, _| {
        workbench.files.last().expect("a file").id
    });
    (file, view, id, cx)
}

fn saved(file: &Path, cx: &mut VisualTestContext) -> String {
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    std::fs::read_to_string(file).expect("read")
}

fn twice(selector: &'static str, cx: &mut VisualTestContext) {
    let position = cx.debug_bounds(selector).expect("shown").center();
    cx.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        modifiers: Modifiers::default(),
        first_mouse: false,
    });
    cx.run_until_parked();
}

fn asked(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.run_until_parked();
    // Its title, without what it says would be lost.
    view.read_with(cx, |workbench, _| workbench.asked())
        .and_then(|text| text.lines().next().map(str::to_owned))
}

#[test]
fn only_whole_web_addresses_are_links() {
    assert!(is_web_address("https://example.com/a"));
    assert!(is_web_address("HTTP://x"));
    assert!(!is_web_address("see https://x"));
    assert!(!is_web_address("https://a b"));
    assert!(!is_web_address("ftp://x"));
}

#[gpui_kit::test]
fn a_typed_cell_is_the_only_thing_that_changes(cx: &mut TestAppContext) {
    let (file, _, _, cx) = shown("csv-edit", "name,note\r\n\"a\",keep\r\nb,old\r\n", cx);
    twice("cell-2-1", cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("new, and more");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        saved(&file, cx),
        "name,note\r\n\"a\",keep\r\nb,\"new, and more\"\r\n"
    );
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(saved(&file, cx), "name,note\r\n\"a\",keep\r\nb,old\r\n");
    cx.simulate_keystrokes("ctrl-shift-z");
    assert!(saved(&file, cx).contains("new, and more"));
}

#[gpui_kit::test]
fn escape_puts_the_cell_back(cx: &mut TestAppContext) {
    let (file, _, _, cx) = shown("csv-escape", "a,b\n1,2\n", cx);
    twice("cell-1-0", cx);
    cx.simulate_input("99");
    cx.simulate_keystrokes("escape");
    assert_eq!(saved(&file, cx), "a,b\n1,2\n");
}

#[gpui_kit::test]
fn a_cell_still_being_typed_in_is_saved(cx: &mut TestAppContext) {
    let (file, _, _, cx) = shown("csv-open-cell", "a\n\n", cx);
    twice("cell-1-0", cx);
    cx.simulate_input("typed");
    assert_eq!(saved(&file, cx), "a\ntyped\n");
    // Opened again, what is typed goes after what is there.
    cx.simulate_keystrokes("enter");
    twice("cell-1-0", cx);
    cx.simulate_input(" on");
    assert_eq!(saved(&file, cx), "a\ntyped on\n");
}

#[gpui_kit::test]
fn clearing_cells_asks_first(cx: &mut TestAppContext) {
    let (file, view, _, cx) = shown("csv-clear", "a,b\n1,2\n", cx);
    click_selector("cell-1-1", cx);
    cx.simulate_keystrokes("delete");
    assert_eq!(asked(&view, cx).as_deref(), Some("Clear selected cells?"));
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "a,b\n1,2\n");
    click_selector("confirm-table-loss", cx);
    cx.run_until_parked();
    assert_eq!(saved(&file, cx), "a,b\n1,\n");
    // Nothing is lost by clearing what is empty.
    cx.simulate_keystrokes("delete");
    assert_eq!(asked(&view, cx), None);
}

#[gpui_kit::test]
fn deleting_rows_and_columns_asks_first(cx: &mut TestAppContext) {
    let (file, view, id, cx) = shown("csv-delete", "a,b,c\n1,2,3\n4,5,6\n", cx);
    click_selector("cell-1-1", cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.delete_table_rows(id, window, cx));
    });
    assert_eq!(asked(&view, cx).as_deref(), Some("Delete selected rows?"));
    assert_eq!(saved(&file, cx), "a,b,c\n1,2,3\n4,5,6\n");
    click_selector("confirm-table-loss", cx);
    cx.run_until_parked();
    assert_eq!(saved(&file, cx), "a,b,c\n4,5,6\n");
    click_selector("cell-1-1", cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.delete_table_columns(id, window, cx));
    });
    assert_eq!(
        asked(&view, cx).as_deref(),
        Some("Delete selected columns?")
    );
    click_selector("confirm-table-loss", cx);
    cx.run_until_parked();
    assert_eq!(saved(&file, cx), "a,c\n4,6\n");
}

#[gpui_kit::test]
fn a_paste_over_values_asks_and_one_that_does_not_fit_changes_nothing(cx: &mut TestAppContext) {
    let (file, view, _, cx) = shown("csv-paste", "a,b\n1,\n3,4\n", cx);
    let put = |text: &str, cx: &mut VisualTestContext| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        cx.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();
    };
    click_selector("cell-1-1", cx);
    put("x", cx);
    assert_eq!(asked(&view, cx), None);
    assert_eq!(saved(&file, cx), "a,b\n1,x\n3,4\n");
    put("one\ttwo\n", cx);
    assert_eq!(asked(&view, cx), None);
    assert!(cx.debug_bounds("table-problem").is_some());
    assert_eq!(saved(&file, cx), "a,b\n1,x\n3,4\n");
    put("y", cx);
    assert_eq!(
        asked(&view, cx).as_deref(),
        Some("Paste over selected cells?")
    );
    assert_eq!(saved(&file, cx), "a,b\n1,x\n3,4\n");
}

#[gpui_kit::test]
fn every_row_and_column_is_there_and_a_large_file_is_only_read(cx: &mut TestAppContext) {
    let row = vec!["v"; 60].join(",");
    let text = format!("{row}\n").repeat(900);
    let (_, view, id, cx) = shown("csv-wide", &text, cx);
    let counts = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        view.update(cx, |this, _| {
            let table = this.table_of(id).expect("table");
            (table.rows(), table.columns, table.document().is_some())
        })
    };
    assert_eq!(counts(&view, cx), (899, 60, true));
    let large = format!("{row}\n").repeat(9000);
    let (_, view, _, cx) = {
        let file =
            std::env::temp_dir().join(format!("orcxide-csv-large-{}.csv", std::process::id()));
        std::fs::write(&file, &large).expect("write");
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.view_file(&file, window, cx));
        });
        cx.run_until_parked();
        (file, view, id, cx)
    };
    let id = view.read_with(cx, |this, _| this.files.last().expect("a file").id);
    view.update(cx, |this, _| {
        let table = this.table_of(id).expect("table");
        assert_eq!((table.rows(), table.columns), (8999, 60));
        assert!(table.document().is_none());
    });
    assert!(cx.debug_bounds("table-read-only").is_some());
}

#[gpui_kit::test]
fn sorting_and_filtering_leave_the_file_as_it_is(cx: &mut TestAppContext) {
    let (file, view, id, cx) = shown("csv-sort", "n\n2\n10\n1\n", cx);
    view.update(cx, |this, cx| {
        this.sort_table(
            id,
            Some(super::Sort {
                column: 0,
                ascending: true,
            }),
            cx,
        );
    });
    cx.run_until_parked();
    let first = view.update(cx, |this, _| this.table_of(id).expect("table").row(1));
    assert_eq!(first, ["1"]);
    view.update(cx, |this, cx| this.filter_table(id, "10".to_owned(), cx));
    let rows = view.update(cx, |this, _| this.table_of(id).expect("table").rows());
    assert_eq!(rows, 1);
    assert_eq!(saved(&file, cx), "n\n2\n10\n1\n");
}
