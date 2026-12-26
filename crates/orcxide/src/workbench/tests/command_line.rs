//! What `orcxide file open` and `orcxide file diff` ask of the window.

use gpui_kit::TestAppContext;

use super::*;
use crate::groups::Item;
use crate::requests::{Asked, listen, tell};

#[gpui_kit::test]
fn a_file_that_is_asked_for_is_shown_only_with_focus(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-asked-{}", std::process::id()));
    let other = root.join("other");
    std::fs::create_dir_all(&other).expect("directory");
    let file = other.join("notes.txt");
    std::fs::write(&file, "one\ntwo\nthree\n").expect("write");
    let socket = root.join("window.sock");
    let (view, cx) = workbench(cx);
    let listener = listen(&socket).expect("listen");
    view.update(cx, |workbench, _| workbench.listen(listener));
    let ask = |asked: Asked, cx: &mut VisualTestContext| {
        tell(&socket, &asked).expect("told");
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.open_asked(window, cx));
        });
        cx.run_until_parked();
    };
    let open = |focus| Asked::Open {
        workspace: Some(other.clone()),
        path: file.clone(),
        line: Some(2),
        column: Some(3),
        focus,
    };
    let here = cx.read_entity(&view, |workbench, _| workbench.workspace().path.clone());

    ask(open(false), cx);
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.workspace().path, here);
        assert!(workbench.file().is_none());
        assert_eq!(workbench.files[0].workspace.as_ref(), Some(&other));
    });
    let diff = Asked::Diff {
        workspace: other.clone(),
        path: "notes.txt".to_owned(),
        focus: false,
    };
    ask(diff, cx);
    cx.read_entity(&view, |workbench, _| {
        assert_eq!(workbench.workspace().path, here);
        let there = workbench
            .workspaces
            .iter()
            .find(|w| w.path.as_ref() == Some(&other));
        assert!(there.expect("there").groups.of(Item::Diff).is_some());
    });

    ask(open(true), cx);
    cx.read_entity(&view, |workbench, cx| {
        assert_eq!(workbench.workspace().path.as_ref(), Some(&other));
        assert_eq!(workbench.cursor_in_file(cx), Some((file.clone(), 2, 3)));
    });
    std::fs::remove_dir_all(&root).expect("remove");
}
