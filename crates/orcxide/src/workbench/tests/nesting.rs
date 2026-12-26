//! Workspaces nested under others: in the list, in their menu, and when a parent goes or sleeps.

use std::path::Path;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::{Details, Removal};

use super::super::Workbench;
use super::super::sections::Section;
use super::sidebar::Scratch;
use super::{active_path, click_selector};

/// Put the worktree `child` under `parent`, and read the list again.
fn nest(
    scratch: &Scratch,
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    (child, parent): (&str, &str),
) {
    let details = Details {
        parent: Some(scratch.worktree(parent)),
        ..Details::default()
    };
    let projects = scratch.projects();
    projects
        .set_details(&scratch.worktree(child), details)
        .expect("nested");
    cx.update(|window, cx| view.update(cx, |this, cx| this.refresh(window, cx)));
    cx.run_until_parked();
}

fn parent_of(scratch: &Scratch, child: &str) -> Option<std::path::PathBuf> {
    let listed = scratch.projects().list();
    let details = listed[0].details.get(&scratch.worktree(child));
    details.and_then(|details| details.parent.clone())
}

fn ask_removal(
    scratch: &Scratch,
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    path: &Path,
) -> String {
    let (repository, path) = (scratch.repository().to_owned(), path.to_owned());
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_removal(repository, path, Removal::default(), window, cx);
        });
    });
    cx.run_until_parked();
    let said = cx.read_entity(view, |this, _| this.asked());
    cx.refresh().expect("drawn");
    said.expect("asked")
}

#[gpui_kit::test]
fn a_parent_is_removed_with_its_children_after_saying_what_each_loses(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-delete", &["top", "mid", "low", "other"]);
    let (view, cx) = scratch.window(cx);
    nest(&scratch, &view, cx, ("mid", "top"));
    nest(&scratch, &view, cx, ("low", "mid"));
    std::fs::write(scratch.worktree("low").join("notes"), "mine").expect("write");
    let said = ask_removal(&scratch, &view, cx, &scratch.worktree("top"));
    assert!(said.contains("Also deletes 2 child workspaces."), "{said}");
    assert!(said.contains("lost: 1\nnotes"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    for name in ["top", "mid", "low"] {
        assert!(scratch.worktree(name).exists(), "{name}");
    }
    ask_removal(&scratch, &view, cx, &scratch.worktree("top"));
    click_selector("remove", cx);
    cx.run_until_parked();
    for name in ["top", "mid", "low"] {
        assert!(!scratch.worktree(name).exists(), "{name}");
    }
    assert!(scratch.worktree("other").exists());
}

#[gpui_kit::test]
fn the_children_can_stay_when_a_parent_goes(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-keep", &["top", "mid", "low"]);
    let (view, cx) = scratch.window(cx);
    nest(&scratch, &view, cx, ("mid", "top"));
    nest(&scratch, &view, cx, ("low", "mid"));
    let said = ask_removal(&scratch, &view, cx, &scratch.worktree("top"));
    assert!(said.contains("Keep children: 2 child workspaces"), "{said}");
    click_selector("keep-children", cx);
    cx.run_until_parked();
    assert!(!scratch.worktree("top").exists());
    assert!(scratch.worktree("mid").exists() && scratch.worktree("low").exists());
    // The child is a top one now, and what was under it stays there.
    assert_eq!(parent_of(&scratch, "mid"), None);
    assert_eq!(parent_of(&scratch, "low"), Some(scratch.worktree("mid")));
}

#[gpui_kit::test]
fn a_child_that_came_after_the_question_is_asked_about_again(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-again", &["top", "mid", "late"]);
    let (view, cx) = scratch.window(cx);
    nest(&scratch, &view, cx, ("mid", "top"));
    ask_removal(&scratch, &view, cx, &scratch.worktree("top"));
    nest(&scratch, &view, cx, ("late", "top"));
    click_selector("remove", cx);
    cx.run_until_parked();
    let said = cx.read_entity(&view, |this, _| this.asked());
    let said = said.expect("asked again");
    assert!(said.contains("Also deletes 2 child workspaces."), "{said}");
    for name in ["top", "mid", "late"] {
        assert!(scratch.worktree(name).exists(), "{name}");
    }
}

#[gpui_kit::test]
fn children_fold_under_their_parent_and_a_picked_parent_takes_a_child(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-fold", &["top", "mid"]);
    let (view, cx) = scratch.window(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_parent(scratch.worktree("mid"), window, cx);
        });
    });
    cx.run_until_parked();
    // Not itself, but the primary checkout and the other worktree.
    let choices = cx.read_entity(&view, |this, _| this.palette_titles());
    assert_eq!(choices.len(), 2, "{choices:?}");
    cx.simulate_input("top");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(parent_of(&scratch, "mid"), Some(scratch.worktree("top")));
    let mid = cx.read_entity(&view, |this, _| {
        let worktrees = &this.sidebar.projects[0].worktrees;
        let at = worktrees.iter().position(|w| w.path.ends_with("mid"));
        at.expect("listed")
    });
    let top = 3 - mid;
    let selector: &'static str = format!("lineage-{top}").leak();
    let child: &'static str = format!("workspace-0-{mid}").leak();
    let parent: &'static str = format!("workspace-0-{top}").leak();
    let (child_at, parent_at) = (cx.debug_bounds(child), cx.debug_bounds(parent));
    let (child_at, parent_at) = (child_at.expect("child"), parent_at.expect("parent"));
    assert!(child_at.origin.x > parent_at.origin.x && child_at.origin.y > parent_at.origin.y);
    click_selector(selector, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds(child).is_none());
    assert_eq!(active_path(&view, cx), None, "the row was not clicked");
    // Revealing the child unfolds what holds it.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.show_workspace(Some(scratch.worktree("mid")), window, cx);
            this.reveal_current(cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(child).is_some());
}

#[gpui_kit::test]
fn a_new_child_workspace_is_made_under_its_parent(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-new", &["top"]);
    let (view, cx) = scratch.window(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let repository = scratch.repository().to_owned();
            this.ask_child(repository, scratch.worktree("top"), window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("under");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let listed = scratch.projects().list();
    let made = listed[0]
        .worktrees
        .iter()
        .find(|w| w.branch.as_deref() == Some("under"))
        .expect("made");
    let parent = listed[0].details[&made.path].parent.clone();
    assert_eq!(parent, Some(scratch.worktree("top")));
}

#[gpui_kit::test]
fn a_hidden_section_is_not_drawn_and_the_only_one_stays(cx: &mut TestAppContext) {
    let scratch = Scratch::new("sections", &[]);
    let (view, cx) = scratch.window(cx);
    let hide = |section, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.update(cx, |this, cx| this.show_section(section, false, cx)));
        cx.run_until_parked();
    };
    // With no bots, the projects are all there is.
    hide(Section::Projects, cx);
    assert!(cx.debug_bounds("projects-heading").is_some());
    let bots = orcxide_core::Bots::new(scratch.root().join("bots"));
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.bots.store = Some(bots);
            this.read_bots();
            cx.notify();
        });
    });
    cx.run_until_parked();
    hide(Section::Projects, cx);
    assert!(cx.debug_bounds("projects-heading").is_none());
    assert!(cx.debug_bounds("workspace-0-0").is_none());
    assert!(cx.debug_bounds("bots-heading").is_some());
    hide(Section::Bots, cx);
    assert!(cx.debug_bounds("bots-heading").is_some());
}
