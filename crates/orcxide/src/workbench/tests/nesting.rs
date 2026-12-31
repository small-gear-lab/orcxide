//! Workspaces nested under others: in the list, in their menu, and when a parent goes or sleeps.

use std::path::Path;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::{Details, Removal};

use super::super::Workbench;
use super::super::project_groups::Naming;
use super::super::sections::Section;
use super::sidebar::Scratch;
use super::sidebar::show;
use super::{active_path, click_selector, menu_of};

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
            this.reveal_current(window, cx);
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
fn a_parent_is_put_to_sleep_with_its_descendants_from_its_menu(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-sleep", &["top", "mid", "low", "other"]);
    let (view, cx) = scratch.window(cx);
    nest(&scratch, &view, cx, ("mid", "top"));
    nest(&scratch, &view, cx, ("low", "mid"));
    for name in ["top", "mid", "low", "other"] {
        show(&view, &scratch.worktree(name), cx);
        // What continues the conversation of an agent is kept.
        let status = scratch.root().join(format!("status-{name}"));
        std::fs::write(crate::status::session_file(&status), name).expect("written");
        view.update(cx, |this, _| {
            let tab = &mut this.workspace_mut().tabs[0];
            tab.agent = Some("claude".to_owned());
            tab.status_file = Some(status.clone());
        });
    }
    cx.refresh().expect("drawn");
    let top = cx.read_entity(&view, |this, _| {
        let worktrees = &this.sidebar.projects[0].worktrees;
        let at = worktrees.iter().position(|w| w.path.ends_with("top"));
        at.expect("listed")
    });
    let row: &'static str = format!("workspace-0-{top}").leak();
    // "Sleep" is the first entry; "With Descendants (2)" the second of its submenu.
    menu_of(row, "down", cx);
    for key in ["right", "down", "enter"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    }
    if cx.read_entity(&view, |this, _| this.asked()).is_some() {
        cx.simulate_keystrokes("tab");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }
    let kept = |name: &str, cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            let path = scratch.worktree(name);
            let found = this
                .workspaces
                .iter()
                .find(|w| w.path.as_ref() == Some(&path));
            let workspace = found.expect("kept");
            let asleep = workspace.asleep.iter().map(|a| a.session.clone());
            (workspace.tabs.len(), asleep.collect::<Vec<_>>())
        })
    };
    for name in ["top", "mid", "low"] {
        assert_eq!(kept(name, cx), (0, vec![name.to_owned()]), "{name}");
    }
    assert_eq!(kept("other", cx), (1, Vec::new()));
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

#[gpui_kit::test]
fn projects_are_grouped_renamed_and_let_go_of_after_a_question(cx: &mut TestAppContext) {
    let scratch = Scratch::new("project-groups", &[]);
    let (view, cx) = scratch.window(cx);
    let repository = scratch.repository().to_owned();
    let group = |scratch: &Scratch| {
        let listed = scratch.projects().list();
        listed[0].repository.settings.group.clone()
    };
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_group_name(Naming::New(repository.clone()), window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_input("web");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let made = group(&scratch).expect("grouped");
    assert_eq!(made.name, "web");
    cx.refresh().expect("drawn");
    let heading: &'static str = format!("project-group:{}", made.id).leak();
    assert!(cx.debug_bounds(heading).is_some());
    // Folding the group folds its projects away.
    click_selector(heading, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-0").is_none());
    click_selector(heading, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("project-0").is_some());
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.ask_project_group_deletion(made.id.clone(), window, cx);
            });
        });
        cx.run_until_parked();
        cx.refresh().expect("drawn");
        let said = cx.read_entity(&view, |this, _| this.asked());
        said.expect("asked")
    };
    let said = ask(cx);
    assert!(said.contains("Delete “web”?"), "{said}");
    assert!(said.contains("repo"), "{said}");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(group(&scratch).is_some());
    ask(cx);
    click_selector("delete-project-group", cx);
    cx.run_until_parked();
    assert_eq!(group(&scratch), None);
    assert_eq!(scratch.projects().list().len(), 1);

    // Ticked, the projects leave the list with their group, and stay on disk.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_group_name(Naming::New(repository.clone()), window, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let again = group(&scratch).expect("grouped");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_project_group_deletion(again.id.clone(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.refresh().expect("drawn");
    // Cancel, "Delete", and then the box: by keys too.
    for key in ["tab", "tab", "space"] {
        cx.simulate_keystrokes(key);
    }
    cx.run_until_parked();
    assert_eq!(scratch.projects().list().len(), 1);
    click_selector("delete-project-group", cx);
    cx.run_until_parked();
    assert_eq!(scratch.projects().list().len(), 0);
    assert!(repository.join(".git").exists());
}

#[gpui_kit::test]
fn a_workspace_dropped_onto_another_is_nested_under_it_unless_that_makes_a_loop(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("nest-drop", &["top", "mid"]);
    let (_view, cx) = scratch.window(cx);
    cx.refresh().expect("drawn");
    let drag = |from: &'static str, onto: &'static str, cx: &mut VisualTestContext| {
        cx.refresh().expect("drawn");
        let from = cx.debug_bounds(from).expect("row").center();
        let onto = cx.debug_bounds(onto).expect("zone").center();
        let none = gpui_kit::Modifiers::none();
        cx.simulate_mouse_down(from, gpui_kit::MouseButton::Left, none);
        cx.simulate_mouse_move(onto, gpui_kit::MouseButton::Left, none);
        cx.simulate_mouse_move(onto, gpui_kit::MouseButton::Left, none);
        cx.simulate_mouse_up(onto, gpui_kit::MouseButton::Left, none);
        cx.run_until_parked();
    };
    // The rows after the primary checkout are those of "mid" and "top", by their names.
    drag("workspace-0-1", "nest-onto:top", cx);
    assert_eq!(parent_of(&scratch, "mid"), Some(scratch.worktree("top")));
    // "top" cannot go under its own child, which is drawn under it now.
    drag("workspace-0-2", "nest-onto:mid", cx);
    assert_eq!(parent_of(&scratch, "top"), None);
}

#[gpui_kit::test]
fn of_folders_chosen_together_the_repositories_are_added_and_the_others_skipped(
    cx: &mut TestAppContext,
) {
    let scratch = Scratch::new("several-folders", &[]);
    let (view, cx) = scratch.window(cx);
    let root = scratch.repository().parent().expect("root").to_owned();
    let (second, plain) = (root.join("second"), root.join("plain"));
    for directory in [&second, &plain] {
        std::fs::create_dir_all(directory).expect("directory");
    }
    super::git(&second, &["init", "-q"]);
    let chosen = vec![second.clone(), plain];
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.folders_picked(chosen, window, cx));
    });
    cx.run_until_parked();
    let listed: Vec<_> = scratch
        .projects()
        .list()
        .into_iter()
        .map(|project| project.repository.path)
        .collect();
    assert!(
        listed.contains(&second.canonicalize().expect("real")),
        "{listed:?}"
    );
    assert_eq!(listed.len(), 2, "{listed:?}");
    cx.read_entity(&view, |this, _| {
        let said = this.sidebar.problem().unwrap_or_default();
        assert!(said.starts_with("Some folders were skipped"), "{said}");
    });
}

#[gpui_kit::test]
fn tabs_that_do_not_fit_are_reached_with_the_buttons_of_the_strip(cx: &mut TestAppContext) {
    let (view, cx) = super::workbench(cx);
    assert!(cx.debug_bounds("tabs-right-0").is_none());
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            for _ in 0..30 {
                this.open_shell_tab(window, cx);
            }
        });
    });
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
    }
    let right = cx.debug_bounds("tabs-right-0");
    assert!(right.is_some(), "no button for the tabs that do not fit");
}

#[gpui_kit::test]
fn the_dialog_of_a_new_workspace_names_any_parent(cx: &mut TestAppContext) {
    let scratch = Scratch::new("nest-field", &["top"]);
    let (view, cx) = scratch.window(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.ask_worktree(scratch.repository().to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("nest-under").is_some());
    cx.update(|_, cx| {
        view.update(cx, |this, cx| {
            this.choose_parent(Some(scratch.worktree("top")), cx);
        });
    });
    cx.simulate_input("chosen");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let listed = scratch.projects().list();
    let made = listed[0]
        .worktrees
        .iter()
        .find(|w| w.branch.as_deref() == Some("chosen"))
        .expect("made");
    let parent = listed[0].details[&made.path].parent.clone();
    assert_eq!(parent, Some(scratch.worktree("top")));
}
