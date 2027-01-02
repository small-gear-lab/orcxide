//! "Attached worktrees" and "PR Checks" of the workspace of a plain folder.

use gpui_kit::{AppContext as _, TestAppContext};
use orcxide_core::Details;

use super::super::side::Side;
use super::sidebar::Scratch;
use super::{click_selector, until};

#[gpui_kit::test]
fn a_folder_workspace_lists_the_worktrees_under_it_and_their_pull_requests(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("attached", &["one", "two"]);
    let folder = scratch.root().join("notes");
    std::fs::create_dir_all(&folder).expect("directory");
    scratch.projects().add(&folder).expect("add");
    let script = scratch.root().join("gh");
    std::fs::write(&script, include_str!("../../../testdata/attached_gh.sh")).expect("stand-in");
    let (view, cx) = scratch.window(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.gh_program = vec!["sh".to_owned(), script.display().to_string()];
            this.show_workspace(Some(folder.clone()), window, cx);
            this.toggle_side(Side::Attached, window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("attached-empty").is_some());
    let details = Details {
        parent: Some(folder.clone()),
        ..Details::default()
    };
    for name in ["one", "two"] {
        let set = scratch
            .projects()
            .set_details(&scratch.worktree(name), details.clone());
        set.expect("nested");
    }
    cx.update(|window, cx| view.update(cx, |this, cx| this.refresh(window, cx)));
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    assert!(cx.debug_bounds("attached-worktree-1").is_some());
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.toggle_side(Side::PrChecks, window, cx));
    });
    until(cx, "asked", |cx| {
        cx.read_entity(&view, |this, _| {
            let said = this.attached_said_for_test();
            said == ["1 failing", "No PR linked"]
        })
    });
    cx.refresh().expect("drawn");
    click_selector("attached-summary-0", cx);
    cx.run_until_parked();
    // A row goes to its workspace, where the sidebar of the folder has no place.
    click_selector("attached-worktree-0", cx);
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert_eq!(this.workspace().path, Some(scratch.worktree("one")));
        assert_eq!(this.shown_side(), Some(Side::Files));
    });
}
