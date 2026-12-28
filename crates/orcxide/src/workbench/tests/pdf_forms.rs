//! A PDF's form, filled in and saved from its tab.

use std::fs;

use gpui_kit::{AppContext as _, TestAppContext};

use super::workbench;
use crate::pdf_form;

#[gpui_kit::test]
fn a_filled_in_pdf_is_unsaved_until_written_and_never_over_what_changed(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-pdf-form-{}", std::process::id()));
    fs::create_dir_all(&root).expect("directory");
    let path = root.join("form.pdf");
    let bytes = pdf_form::tests::sample();
    fs::write(&path, &bytes).expect("write");
    let (view, cx) = workbench(cx);
    cx.update(|window, cx| view.update(cx, |this, cx| this.view_file(&path, window, cx)));
    cx.run_until_parked();
    let form = pdf_form::read(&bytes).expect("read");
    let field = form.widgets[0].field;
    let id = cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let id = this.file().expect("a tab").id;
            this.take_form(
                id,
                (bytes.clone(), pdf_form::read(&bytes).expect("read")),
                window,
                cx,
            );
            this.fill_field(id, field, "Bob", window, cx);
            id
        })
    });
    let unsaved = |cx: &gpui_kit::VisualTestContext| {
        cx.read_entity(&view, |this, cx| this.unsaved_files(cx).len())
    };
    assert_eq!(unsaved(cx), 1);
    // What says what the file says is nothing to save.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.fill_field(id, field, "Ann", window, cx);
        });
    });
    assert_eq!(unsaved(cx), 0);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.fill_field(id, field, "Bob", window, cx);
        });
    });
    // Written meanwhile by another: it stays, and the tab stays unsaved.
    let mut other = bytes.clone();
    other.extend(b"% a note\n");
    fs::write(&path, &other).expect("write");
    cx.update(|window, cx| view.update(cx, |this, cx| this.follow_disk(window, cx)));
    cx.run_until_parked();
    assert_eq!(unsaved(cx), 1);
    assert!(!cx.update(|_, cx| view.update(cx, |this, cx| this.write_form(id, cx))));
    assert_eq!((fs::read(&path).expect("read"), unsaved(cx)), (other, 1));
    fs::write(&path, &bytes).expect("write");
    assert!(cx.update(|_, cx| view.update(cx, |this, cx| this.write_form(id, cx))));
    assert_eq!(unsaved(cx), 0);
    let written = pdf_form::read(&fs::read(&path).expect("read")).expect("read");
    assert_eq!(written.values[&field], "Bob");
    fs::remove_dir_all(&root).expect("remove");
}
