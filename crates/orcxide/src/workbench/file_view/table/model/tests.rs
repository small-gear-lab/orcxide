use std::collections::BTreeMap;

use super::*;

fn document(source: &str) -> Document {
    Document::parse(source.to_owned(), ',').expect("parsed")
}

fn cell(row: usize, column: usize, value: &str) -> Mutation {
    Mutation::Cells(vec![CellEdit {
        row,
        column,
        value: value.to_owned(),
    }])
}

#[test]
fn quotes_keep_separators_and_line_ends() {
    let text = "a,b\r\n\"1,2\",\"say \"\"hi\"\"\nthere\"\n,\n";
    assert_eq!(
        document(text).rows,
        [
            vec!["a", "b"],
            vec!["1,2", "say \"hi\"\nthere"],
            vec!["", ""]
        ]
    );
    // Every row is kept, whatever their number.
    assert_eq!(document(&"1\n".repeat(900)).rows.len(), 900);
    let (spans, columns) = index(text, ',').expect("indexed");
    assert_eq!((spans.len(), columns), (3, 2));
    assert_eq!(record(text, ',', spans[1]), ["1,2", "say \"hi\"\nthere"]);
}

#[test]
fn an_edited_cell_leaves_the_rest_as_it_was_written() {
    let text = "\"a\", b ,c\r\n1,\"2\",3\r\n4,5";
    let typed = document(text).mutated(&cell(1, 2, "x,y")).expect("edited");
    assert_eq!(typed, "\"a\", b ,c\r\n1,\"2\",\"x,y\"\r\n4,5");
    // A short record is filled up to the cell.
    let filled = document(text).mutated(&cell(2, 2, "6")).expect("edited");
    assert_eq!(filled, "\"a\", b ,c\r\n1,\"2\",3\r\n4,5,6");
}

#[test]
fn rows_and_columns_are_added_moved_and_removed() {
    let text = "a,b,c\n1,2,3\n4,5,6\n";
    let changed = |mutation| document(text).mutated(&mutation).expect("changed");
    assert_eq!(
        changed(Mutation::InsertRows {
            at: 1,
            rows: vec![vec![String::new(); 3]]
        }),
        "a,b,c\n,,\n1,2,3\n4,5,6\n"
    );
    assert_eq!(changed(Mutation::DeleteRows(vec![1])), "a,b,c\n4,5,6\n");
    assert_eq!(
        changed(Mutation::InsertColumn {
            at: 1,
            label: "Column 4".to_owned()
        }),
        "a,Column 4,b,c\n1,,2,3\n4,,5,6\n"
    );
    assert_eq!(changed(Mutation::DeleteColumns(vec![0, 2])), "b\n2\n5\n");
    assert_eq!(
        changed(Mutation::MoveColumn { from: 0, to: 2 }),
        "b,c,a\n2,3,1\n5,6,4\n"
    );
    assert_eq!(changed(Mutation::DeleteColumns(vec![0, 1, 2])), "");
}

#[test]
fn a_table_over_the_limit_of_edits_is_not_written() {
    let text = format!("a\n{}", "x".repeat(READ_ONLY_FROM - 10));
    let long = "y".repeat(100);
    assert_eq!(
        document(&text).mutated(&cell(0, 0, &long)),
        Err(Problem::EditBudget)
    );
}

#[test]
fn the_delimiter_is_found_as_orca_finds_it() {
    let found = |text| detect_delimiter("a.csv", text, false);
    assert_eq!(found("a,b\n1,2\n"), ',');
    assert_eq!(found("a;b\n1,5;2\n3;4\n"), ';');
    assert_eq!(found("a\tb\n1\t2\n"), '\t');
    assert_eq!(found("\u{feff}\n\na;b;c\n1;2;3\n"), ';');
    assert_eq!(found("name, first;age\nx;1\ny;2\n"), ';');
    assert_eq!(detect_delimiter("a.TSV", "a,b", false), '\t');
}

#[test]
fn a_typed_comma_does_not_turn_the_file_into_a_comma_one() {
    let text = "a;b\n1;2\n";
    let document = Document::parse(text.to_owned(), ';').expect("parsed");
    let typed = document.mutated(&cell(0, 1, "x,y,z")).expect("edited");
    assert_eq!(detect_delimiter("a.csv", &typed, false), ';');
}

#[test]
fn a_step_is_taken_back_and_done_again_only_on_its_own_text() {
    let mut history = History::<u8>::default();
    history.record("é,1\n", "é,2\n", 1);
    history.record("é,2\n", "è,2\n", 2);
    assert!(history.travel("other", true).is_none());
    assert_eq!(history.travel("è,2\n", true), Some(("é,2\n".to_owned(), 2)));
    assert_eq!(history.travel("é,2\n", true), Some(("é,1\n".to_owned(), 1)));
    assert_eq!(
        history.travel("é,1\n", false),
        Some(("é,2\n".to_owned(), 1))
    );
}

#[test]
fn copying_and_pasting_go_by_tabs() {
    let rows = document("a,b\n1,\"x\ny\"\n2,3\n").rows;
    let selection = Selection {
        anchor: Position { row: 1, column: 0 },
        focus: Position { row: 2, column: 1 },
    };
    let text = copied(&selection, &rows, None).expect("copied");
    assert_eq!(text, "1\t\"x\ny\"\n2\t3");
    let edits = pasted(&text, &selection, 3, 2, None).expect("pasted");
    assert_eq!(edits.len(), 4);
    assert_eq!(edits[1].value, "x\ny");
    // One value fills the selection.
    assert!(
        pasted("z", &selection, 3, 2, None)
            .expect("filled")
            .iter()
            .all(|edit| edit.value == "z")
    );
    // Nothing is cut off what does not fit.
    assert!(matches!(
        pasted("1\t2\t3", &selection, 3, 2, None),
        Err(Problem::PasteExceedsTable)
    ));
}

#[test]
fn a_filter_and_a_sort_show_records_in_another_order() {
    let rows = document("n,v\na,10\nb,9\nc,\nd,1.5\n").rows;
    let sort = |ascending| {
        inspected(
            &rows,
            "",
            Some(Sort {
                column: 1,
                ascending,
            }),
            ',',
        )
    };
    assert_eq!(sort(true), Some(vec![3, 4, 2, 1]));
    assert_eq!(sort(false), Some(vec![1, 2, 4, 3]));
    assert_eq!(inspected(&rows, "B", None, ','), Some(vec![2]));
    assert_eq!(inspected(&rows, "", None, ','), None);
    let amounts = document("v\n$10\n$9\n-$5\n").rows;
    let sorted = inspected(
        &amounts,
        "",
        Some(Sort {
            column: 0,
            ascending: true,
        }),
        ',',
    );
    assert_eq!(sorted, Some(vec![3, 2, 1]));
    let names = document("v\nitem10\nItem2\n").rows;
    let sorted = inspected(
        &names,
        "",
        Some(Sort {
            column: 0,
            ascending: true,
        }),
        ',',
    );
    assert_eq!(sorted, Some(vec![2, 1]));
}

#[test]
fn the_widths_of_columns_go_with_them() {
    let widths = BTreeMap::from([(0, 100.0), (2, 200.0)]);
    assert_eq!(
        remapped_widths(&widths, 3, &Mutation::MoveColumn { from: 0, to: 2 }),
        BTreeMap::from([(1, 200.0), (2, 100.0)])
    );
    assert_eq!(
        remapped_widths(&widths, 3, &Mutation::DeleteColumns(vec![0])),
        BTreeMap::from([(1, 200.0)])
    );
}
