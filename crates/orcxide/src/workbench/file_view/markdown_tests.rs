//! What is done with Markdown in a window on a directory of the test.

use std::fs;
use std::path::Path;

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_core::templates::templates;

use crate::workbench::Workbench;
use crate::workbench::diff::tests::{repository, scratch, window};

fn press(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn open(view: &Entity<Workbench>, path: &Path, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(path, window, cx));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_new_file_is_made_from_a_template_without_writing_over(cx: &mut TestAppContext) {
    let root = scratch("md-new-markdown");
    repository(&root);
    fs::create_dir_all(root.join(".orca/templates")).expect("directory");
    fs::write(root.join(".orca/templates/plan.md"), "# {{filename}}\n").expect("write");
    fs::write(root.join("untitled.md"), "mine\n").expect("write");
    let (view, cx) = window(&root, cx);
    let found = templates(&root);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.add_markdown(found.first(), window, cx);
        });
    });
    cx.run_until_parked();
    let text = cx.read(|cx| view.read(cx).file_text(cx));
    assert_eq!(text, "# untitled-2.md\n");
    assert!(cx.read(|cx| view.read(cx).shows_source()));
    assert_eq!(
        fs::read_to_string(root.join("untitled.md")).expect("read"),
        "mine\n"
    );
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_preview_is_searched_and_its_links_followed(cx: &mut TestAppContext) {
    let root = scratch("md-preview");
    repository(&root);
    fs::write(root.join("index.md"), "two [[guide]] Two\n\n$$\nx^2\n$$\n").expect("write");
    fs::write(root.join("guide.md"), "# One\n\n## Deep part\n").expect("write");
    let (view, cx) = window(&root, cx);
    open(&view, &root.join("index.md"), cx);
    assert!(cx.debug_bounds("formula").is_some());

    cx.update(|_, cx| crate::workbench::bind_keys(cx));
    cx.simulate_keystrokes("ctrl-f");
    cx.run_until_parked();
    cx.simulate_input("two");
    cx.run_until_parked();
    assert!(cx.debug_bounds("preview-found-1/2").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("preview-found-2/2").is_some());
    press("preview-next", cx);
    assert!(cx.debug_bounds("preview-found-1/2").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("preview-search").is_none());

    let follow = |url: &'static str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let id = workbench.file().expect("file").id;
                workbench.follow_link(id, url, window, cx);
            });
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let file = view.read(cx).file().expect("file");
            let name = file
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            (name.unwrap_or_default(), file.said.clone())
        })
    };
    let missing = follow("#orca-doc-link=nowhere", cx);
    assert_eq!(missing.1.as_deref(), Some("No document is named “nowhere”"));
    assert_eq!(
        follow("#orca-doc-link=guide%23Deep%20part", cx).0,
        "guide.md"
    );
    assert_eq!(follow("index.md", cx).0, "index.md");
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_link_is_completed_in_the_source(cx: &mut TestAppContext) {
    let root = scratch("md-complete");
    repository(&root);
    fs::write(root.join("guide.md"), "# One\n").expect("write");
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.add_markdown(None, window, cx));
    });
    cx.run_until_parked();
    cx.simulate_input("see [[gui");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| view.read(cx).file_text(cx)), "see [[guide]]");
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_pdf_that_is_there_is_asked_about(cx: &mut TestAppContext) {
    let root = scratch("md-export");
    repository(&root);
    fs::write(root.join("doc.md"), "# Doc\n").expect("write");
    fs::write(root.join("doc.pdf"), "mine").expect("write");
    let (view, cx) = window(&root, cx);
    open(&view, &root.join("doc.md"), cx);
    press("export-pdf", cx);
    let to = root.join("doc.pdf");
    cx.simulate_new_path_selection(|_| Some(to.clone()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("replace").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&to).expect("read"), "mine");
    let _ = fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_note_on_a_preview_is_kept_with_what_it_is_on_and_goes_with_the_setting(
    cx: &mut TestAppContext,
) {
    let root = scratch("md-review-notes");
    repository(&root);
    let file = root.join("guide.md");
    fs::write(&file, "Words here.\nAnd more.\n\nLast.\n").expect("write");
    let (view, cx) = window(&root, cx);
    open(&view, &file, cx);
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("preview-notes").is_none());
    let preview = cx.debug_bounds("markdown-preview").expect("shown");
    let at = preview.origin + gpui_kit::point(gpui_kit::px(20.0), gpui_kit::px(8.0));
    let id = cx.read(|cx| view.read(cx).files[0].id);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.note_on_block(id, at, window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("Say why.");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let kept = cx.read(|cx| {
        let notes = view.read(cx).notes.by.values().flatten().cloned();
        notes.collect::<Vec<_>>()
    });
    assert_eq!(kept.len(), 1, "{kept:?}");
    let note = &kept[0];
    assert_eq!(
        (note.path.as_str(), note.start_line, note.line),
        ("guide.md", Some(1), 2)
    );
    assert_eq!(note.markdown.as_deref(), Some("> Words here.\n> And more."));
    assert!(cx.debug_bounds("preview-notes").is_some());
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.editing.config.markdown_review_notes = false;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("preview-notes").is_none());
    let _ = fs::remove_dir_all(&root);
}
