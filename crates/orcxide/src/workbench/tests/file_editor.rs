//! What is opened in the editor of files, and what is done there.

use super::*;

/// A directory of its own for a test.
fn directory(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("directory");
    directory
}

fn show(view: &Entity<Workbench>, file: &Path, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.view_file(file, window, cx));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_file_of_many_megabytes_is_edited_and_saved(cx: &mut TestAppContext) {
    let root = directory("large");
    let file = root.join("large.rs");
    let text = "fn a() {}\n".repeat(400_000);
    std::fs::write(&file, &text).expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    assert_eq!(view.read_with(cx, Workbench::file_text).len(), text.len());
    cx.simulate_keystrokes("x ctrl-s");
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        format!("x{text}")
    );
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_file_over_the_limit_is_not_opened(cx: &mut TestAppContext) {
    let root = directory("over");
    let file = root.join("over.txt");
    std::fs::File::create(&file)
        .and_then(|file| file.set_len(50 * 1024 * 1024 + 1))
        .expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    assert_eq!(view.read_with(cx, Workbench::text_in_file), None);
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn markdown_over_the_limit_of_the_preview_says_so(cx: &mut TestAppContext) {
    let root = directory("large-markdown");
    let file = root.join("large.md");
    std::fs::write(&file, "words\n\n".repeat(1_300_000)).expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    assert!(cx.debug_bounds("preview-too-large").is_some());
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn front_matter_has_a_box_that_can_be_hidden(cx: &mut TestAppContext) {
    let root = directory("front-matter");
    let file = root.join("page.md");
    std::fs::write(&file, "---\ntitle: A page\ndraft: true\n---\n\n# Body\n").expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    assert!(cx.debug_bounds("front-matter").is_some());
    click_selector("front-matter-button", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("front-matter").is_none());
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_file_that_cannot_be_shown_offers_the_default_app(cx: &mut TestAppContext) {
    let root = directory("binary");
    let file = root.join("data.bin");
    std::fs::write(&file, [0_u8, 1, 2, 0, 255, 254]).expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    // The words, and under them the button, in the middle of the view, as in Orca.
    let said = cx.debug_bounds("cannot-show").expect("said");
    let button = cx.debug_bounds("open-default-app").expect("offered");
    assert!(said.bottom() <= button.top(), "{said:?} {button:?}");
    let off = said.center().x - button.center().x;
    assert!(off.abs() < gpui_kit::px(1.0), "{said:?} {button:?}");
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_code_block_of_the_preview_can_be_copied(cx: &mut TestAppContext) {
    let root = directory("copy-code");
    let file = root.join("page.md");
    std::fs::write(&file, "```sh\nmake\n```\n").expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    // The button is there once the pointer is on the preview.
    let at = cx.debug_bounds("copy-code").expect("a button").center();
    cx.simulate_mouse_move(at, None, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    click_selector("copy-code", cx);
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("make".to_owned())
    );
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_picture_of_the_preview_is_shown_large(cx: &mut TestAppContext) {
    let root = directory("lightbox");
    image::RgbaImage::new(120, 80)
        .save(root.join("pixel.png"))
        .expect("picture");
    let file = root.join("page.md");
    std::fs::write(&file, "![A picture](pixel.png)\n").expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    let preview = cx.debug_bounds("markdown-preview").expect("preview");
    let inside = preview.origin + gpui_kit::point(px(40.), px(40.));
    cx.simulate_click(inside, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("lightbox").is_some());
    click_selector("picture-copy", cx);
    let copied = cx.read_from_clipboard().expect("clipboard");
    assert!(matches!(
        copied.entries().first(),
        Some(gpui_kit::ClipboardEntry::Image(_))
    ));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("lightbox").is_none());
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_carousel_of_the_preview_steps_through_its_pictures(cx: &mut TestAppContext) {
    let root = directory("carousel");
    for name in ["a.png", "b.png"] {
        image::RgbaImage::new(40, 30)
            .save(root.join(name))
            .expect("picture");
    }
    let file = root.join("page.md");
    std::fs::write(
        &file,
        "```carousel\n![A](a.png)\n<!-- slide -->\n![B](b.png)\n```\n",
    )
    .expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &file, cx);
    assert!(cx.debug_bounds("carousel").is_some());
    click_selector("carousel-expand", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("lightbox").is_some());
    click_selector("picture-next", cx);
    cx.run_until_parked();
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert!(cx.debug_bounds("lightbox").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("lightbox").is_none());
    click_selector("carousel-next", cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("carousel").is_some());
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn autosave_formats_and_what_is_typed_meanwhile_stays(cx: &mut TestAppContext) {
    let root = directory("format");
    let file = root.join("a.txt");
    std::fs::write(&file, "one\n").expect("write");
    let (view, cx) = workbench(cx);
    let format = ["sed", "-i", "$aformatted"];
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            workbench.editing.config.format_on_save = true;
            workbench.set_formatters([("txt".to_owned(), format.map(str::to_owned).into())].into());
            workbench.set_autosave(true);
        });
    });
    show(&view, &file, cx);
    cx.simulate_input("two ");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        "two one\nformatted\n"
    );
    // The cursor stays where it was, and the copy that was formatted is gone.
    cx.simulate_input("x");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        "two xone\nformatted\nformatted\n"
    );
    assert_eq!(std::fs::read_dir(&root).expect("list").count(), 1);
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn an_untitled_file_is_named_when_it_is_saved_and_nothing_is_written_over(cx: &mut TestAppContext) {
    let root = directory("untitled");
    std::fs::write(root.join("taken.md"), "kept").expect("write");
    let (view, cx) = workbench(cx);
    let taken = root.join("taken.md");
    show(&view, &taken, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.workspaces[workbench.active].path = Some(root.clone());
            workbench.add_markdown(None, window, cx);
        });
    });
    cx.run_until_parked();
    let made = cx.read_entity(&view, |workbench, _| {
        workbench.file().expect("a file").path.clone()
    });
    assert_eq!(made, root.join("untitled.md"));
    cx.simulate_input("text");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("save-as").is_some());
    // The name of the file is selected, so typing replaces it.
    cx.simulate_input("a/b");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("save-as-error").is_some());
    cx.simulate_keystrokes("ctrl-a");
    let name = "named";
    cx.simulate_input(name);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("save-as").is_none());
    let named = root.join(format!("{name}.md"));
    assert_eq!(std::fs::read_to_string(&named).expect("read"), "text");
    assert!(!made.exists());
    assert_eq!(std::fs::read_to_string(&taken).expect("read"), "kept");
    std::fs::remove_dir_all(&root).expect("remove");
}

#[gpui_kit::test]
fn a_new_file_that_nothing_was_put_into_goes_with_its_tab(cx: &mut TestAppContext) {
    let root = directory("untouched");
    std::fs::write(root.join("other.md"), "kept").expect("write");
    let (view, cx) = workbench(cx);
    show(&view, &root.join("other.md"), cx);
    let new = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.workspaces[workbench.active].path = Some(root.clone());
                workbench.add_markdown(None, window, cx);
            });
        });
        cx.run_until_parked();
        cx.read_entity(&view, |workbench, _| {
            workbench.file().expect("a file").path.clone()
        })
    };
    let close = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("ctrl-w");
        cx.run_until_parked();
    };

    // It is remembered as not named yet, so that it is the same after a restart.
    let made = new(cx);
    let saved = cx.read_entity(&view, |workbench, _| {
        let workspace = workbench.workspace().path.clone();
        workbench.saved_files(workspace.as_deref())
    });
    let remembered = saved.iter().find(|file| file.path == made);
    assert!(remembered.expect("remembered").untitled.is_some());
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let at = workbench.active;
            workbench.drop_files(|file| file.path == made, cx);
            let id = workbench.reopen_file(at, &made, false, window, cx);
            workbench.restore_untitled(id, remembered.expect("remembered"));
            workbench.show_file_tab(id, window, cx);
        });
    });
    cx.run_until_parked();
    close(cx);
    assert!(!made.exists());

    // What was typed is asked about, and giving it up leaves nothing of the file either.
    let made = new(cx);
    cx.simulate_input("text");
    close(cx);
    assert!(made.exists());
    click_selector("discard", cx);
    assert!(!made.exists());

    // Something that was written to it from elsewhere stays, and so does a file that was given a name.
    let made = new(cx);
    std::fs::write(&made, "from an agent").expect("write");
    close(cx);
    assert!(made.exists());
    std::fs::remove_file(&made).expect("removed");
    let made = new(cx);
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| {
            std::fs::rename(&made, root.join("named.md")).expect("renamed");
            workbench.follow_files(&root, "untitled.md", "named.md");
        });
    });
    close(cx);
    assert!(root.join("named.md").exists());
    let _ = std::fs::remove_dir_all(&root);
}
