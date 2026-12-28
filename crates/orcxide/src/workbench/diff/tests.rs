//! The source control view, on repositories made for the test.

use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use orcxide_core::{Operation, Resolution, ReviewNotes, Scope};
use orcxide_terminal::SpawnOptions;

use super::Act;
use super::refresh::EVERY;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::workbench::{Workbench, bind_keys};

/// `git` there, as someone who signs nothing and runs no hooks; what it printed.
pub(in crate::workbench) fn git(directory: &Path, arguments: &[&str]) -> String {
    let done = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git");
    assert!(done.status.success(), "git {arguments:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// An empty directory of this test.
pub(in crate::workbench) fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    root.canonicalize().expect("canonical")
}

/// A repository on `main` with one commit, of the file `a`, and its own identity, for what the window commits.
pub(in crate::workbench) fn repository(root: &Path) {
    git(root, &["init", "-q", "-b", "main"]);
    for [name, value] in [
        ["user.name", "Test"],
        ["user.email", "test@example.invalid"],
        ["commit.gpgsign", "false"],
        ["core.hooksPath", "/dev/null"],
    ] {
        git(root, &["config", name, value]);
    }
    std::fs::write(root.join("a"), "one\n").expect("write");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "one"]);
}

/// A window on the repository, with the source control view open.
pub(in crate::workbench) fn window<'a>(
    root: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.to_owned()),
    };
    let (view, cx) = cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    });
    cx.simulate_keystrokes("ctrl-shift-g");
    cx.run_until_parked();
    (view, cx)
}

#[gpui_kit::test]
fn a_message_of_several_lines_is_committed_with_ctrl_and_return(cx: &mut TestAppContext) {
    let root = scratch("message");
    repository(&root);
    std::fs::write(root.join("a"), "two\n").expect("write");
    git(&root, &["add", "-A"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.focus_message(window, cx));
    });
    cx.simulate_input("Subject");
    cx.simulate_keystrokes("enter enter");
    cx.simulate_input("# Body, not a comment");
    cx.run_until_parked();
    assert_eq!(git(&root, &["rev-list", "--count", "HEAD"]), "1");
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert_eq!(
        git(&root, &["log", "-1", "--format=%B"]),
        "Subject\n\n# Body, not a comment"
    );
    assert_eq!(cx.read(|cx| view.read(cx).message(cx)), "");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn what_changes_outside_the_window_shows_up(cx: &mut TestAppContext) {
    let root = scratch("refresh");
    repository(&root);
    let (view, cx) = window(&root, cx);
    let files = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.read(|cx| view.read(cx).diff.files.len())
    };
    cx.update(|window, _| window.activate_window());
    assert_eq!(files(cx), 0);
    std::fs::write(root.join("a"), "two\n").expect("write");
    assert_eq!(files(cx), 0);
    cx.executor().advance_clock(EVERY);
    assert_eq!(files(cx), 1);
    // Not while the view is put away.
    cx.simulate_keystrokes("ctrl-shift-g");
    std::fs::write(root.join("b"), "new\n").expect("write");
    cx.executor().advance_clock(EVERY * 3);
    assert_eq!(files(cx), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_commit_of_the_history_is_picked_and_left_when_it_is_gone(cx: &mut TestAppContext) {
    let root = scratch("picked");
    repository(&root);
    std::fs::write(root.join("b"), "new\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "two"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_history(window, cx));
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let history = workbench.diff.log.read.clone().expect("read");
            let commit = history.expect("listed").commits[0].clone();
            assert_eq!(commit.subject, "two");
            let scope = Scope::Commit(commit.id);
            workbench.pick_scope(scope, Some(commit), window, cx);
        });
    });
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let review = &view.read(cx).diff;
            let paths = review.files.iter().map(|f| f.path.clone());
            (review.scope, paths.collect::<Vec<_>>())
        })
    };
    assert_eq!(shown(cx).1, ["b"]);
    // Rewritten outside, the commit is no longer one of the branch.
    git(&root, &["reset", "-q", "--hard", "HEAD^"]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.read_changes(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(shown(cx), (Scope::Uncommitted, Vec::new()));
    let _ = std::fs::remove_dir_all(&root);
}

/// A merge that stopped: `a` changed on both sides, and `gone`, deleted here, changed there.
fn stopped_merge(root: &Path) {
    repository(root);
    std::fs::write(root.join("gone"), "base\n").expect("write");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "two"]);
    git(root, &["switch", "-q", "-c", "other"]);
    std::fs::write(root.join("a"), "theirs\n").expect("write");
    std::fs::write(root.join("gone"), "theirs\n").expect("write");
    git(root, &["commit", "-qam", "theirs"]);
    git(root, &["switch", "-q", "main"]);
    git(root, &["rm", "-q", "gone"]);
    std::fs::write(root.join("a"), "ours\n").expect("write");
    git(root, &["commit", "-qam", "ours"]);
    let merged = Command::new("git")
        .args(["merge", "other"])
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git");
    assert!(!merged.status.success());
}

fn asked(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.run_until_parked();
    cx.read(|cx| view.read(cx).asked())
}

#[gpui_kit::test]
fn a_merge_is_aborted_only_after_what_it_loses_was_named(cx: &mut TestAppContext) {
    let root = scratch("abort");
    stopped_merge(&root);
    let (view, cx) = window(&root, cx);
    let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();
    std::fs::write(root.join("a"), "by hand\n").expect("write");
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.ask_abort(window, cx));
        });
        asked(&view, cx).expect("asked")
    };
    let said = ask(cx);
    for wanted in [
        "Abort merge?",
        "Uncommitted changes that will be lost: 2\na\ngone",
        "This cannot be undone.",
    ] {
        assert!(said.contains(wanted), "{wanted:?} not in {said:?}");
    }
    // Return keeps the merge.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(read("a").as_deref(), Some("by hand\n"));
    assert!(root.join(".git/MERGE_HEAD").exists());
    ask(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(read("a").as_deref(), Some("ours\n"));
    assert_eq!(read("gone"), None);
    assert!(!root.join(".git/MERGE_HEAD").exists());
    cx.read(|cx| {
        let review = &view.read(cx).diff;
        assert_eq!((review.files.len(), &review.source.paused), (0, &None));
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn conflicts_are_solved_and_the_merge_goes_on(cx: &mut TestAppContext) {
    let root = scratch("solve");
    stopped_merge(&root);
    let (view, cx) = window(&root, cx);
    let solve = |path: &str, resolution: Resolution, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                let conflict = workbench.conflict_of(path).expect("in conflict").clone();
                workbench.solve(&conflict, resolution, window, cx);
            });
        });
        cx.run_until_parked();
    };
    // Deleting a file that is there is asked about first.
    solve("gone", Resolution::KeepDeletion, cx);
    let said = asked(&view, cx).expect("asked");
    assert!(
        said.contains("Files that will be deleted: 1\ngone"),
        "{said:?}"
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(root.join("gone").exists());
    solve("gone", Resolution::KeepDeletion, cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(!root.join("gone").exists());

    std::fs::write(root.join("a"), "both\n").expect("write");
    solve("a", Resolution::MarkResolved, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            assert_eq!(workbench.diff.source.conflicts, []);
            workbench.act(Act::Proceed(Operation::Merge), window, cx);
        });
    });
    cx.run_until_parked();
    assert!(!root.join(".git/MERGE_HEAD").exists());
    assert_eq!(
        git(&root, &["log", "-1", "--format=%s"]),
        "Merge branch 'other'"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The bodies of the notes that are kept for `root`, as the file has them.
fn kept(store: &ReviewNotes, root: &Path) -> Vec<(String, String)> {
    let notes = store.read().expect("read");
    let notes = notes.get(root).cloned().unwrap_or_default();
    notes.into_iter().map(|n| (n.lines(), n.body)).collect()
}

#[gpui_kit::test]
fn notes_of_several_lines_are_kept_changed_and_cleared_after_a_question(cx: &mut TestAppContext) {
    let root = scratch("notes-root");
    repository(&root);
    std::fs::write(root.join("a"), "one\ntwo\nthree\n").expect("write");
    let data = scratch("notes-data");
    let store = ReviewNotes::beside(&data.join("registry.json"));
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_review_notes(Some(store.clone()), cx);
            workbench.show_file("a".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let line = |number| DiffLinePosition::new("a", DiffSide::Modified, number);

    // Shift and return starts a new line; return keeps the note, and shift and a click make it reach further.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.write_note(&line(2), false, window, cx);
        });
    });
    cx.simulate_input("why");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("here");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.write_note(&line(3), true, window, cx);
        });
    });
    cx.simulate_keystrokes("enter");
    assert_eq!(kept(&store, &root), [("2-3".into(), "why\nhere".into())]);

    // Escape writes nothing.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.write_note(&line(1), false, window, cx);
        });
    });
    cx.simulate_input("no");
    cx.simulate_keystrokes("escape");
    assert!(cx.read_entity(&view, |w, _| w.diff.writing.is_none()));

    // A kept note is changed in its place, and one that is emptied stays as it was.
    let id = cx.read_entity(&view, |w, _| w.shown_notes()[0].id);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.edit_note(id, window, cx));
    });
    cx.simulate_input("!");
    cx.simulate_keystrokes("enter");
    assert_eq!(kept(&store, &root), [("2-3".into(), "why\nhere!".into())]);

    // What the file has is shown again in a window that reads it.
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.notes.by.clear();
            workbench.set_review_notes(Some(store.clone()), cx);
            assert_eq!(workbench.notes_under(&root), 1);
        });
    });

    // Clearing asks first, and cancelling keeps them.
    // Return presses Cancel.
    for (keys, left) in [("enter", 1), ("tab enter", 0)] {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.ask_clear_notes(window, cx));
        });
        cx.simulate_keystrokes(keys);
        assert_eq!(kept(&store, &root).len(), left);
    }
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&data);
}

#[gpui_kit::test]
fn the_menu_of_a_commit_copies_its_message_and_name(cx: &mut TestAppContext) {
    let root = scratch("commit-menu");
    repository(&root);
    std::fs::write(root.join("a"), "two\n").expect("write");
    git(&root, &["commit", "-qam", "two\n\nwhy it is two"]);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.toggle_history(window, cx));
    });
    cx.run_until_parked();
    // The entries of the menu are counted from 1: the browser, the hash, the message.
    let choose = |entry: usize, cx: &mut VisualTestContext| {
        let at = cx.debug_bounds("commit-0").expect("the commit").center();
        let button = gpui_kit::MouseButton::Right;
        cx.simulate_mouse_down(at, button, gpui_kit::Modifiers::default());
        cx.simulate_mouse_up(at, button, gpui_kit::Modifiers::default());
        cx.run_until_parked();
        for _ in 0..entry {
            cx.simulate_keystrokes("down");
        }
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    };
    let copied = |cx: &mut VisualTestContext| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };
    choose(3, cx);
    assert_eq!(copied(cx), "two\n\nwhy it is two");
    choose(2, cx);
    assert_eq!(copied(cx), git(&root, &["rev-parse", "HEAD"]));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_changed_picture_is_shown_as_it_was_and_as_it_is(cx: &mut TestAppContext) {
    // Not pictures that can be drawn: what is tested is which sides there are.
    let root = scratch("picture-diff");
    repository(&root);
    std::fs::write(root.join("p.png"), b"\0before").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "a picture"]);
    std::fs::write(root.join("p.png"), b"\0after").expect("write");
    std::fs::write(root.join("new.png"), b"\0new").expect("write");
    let (view, cx) = window(&root, cx);
    let show = |path: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.show_file(path.to_owned(), window, cx);
            });
        });
        cx.run_until_parked();
    };
    show("p.png", cx);
    let before = cx.debug_bounds("picture-before").expect("the old one");
    let after = cx.debug_bounds("picture-after").expect("the new one");
    assert!(cx.debug_bounds("picture-before-none").is_none());
    // In one column, one is over the other.
    assert!(before.origin.y < after.origin.y);
    cx.update(|_, cx| view.update(cx, |workbench, cx| workbench.set_side_by_side(true, cx)));
    cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    let before = cx.debug_bounds("picture-before").expect("the old one");
    let after = cx.debug_bounds("picture-after").expect("the new one");
    assert_eq!(before.origin.y, after.origin.y);
    assert!(before.origin.x < after.origin.x);
    show("new.png", cx);
    assert!(cx.debug_bounds("picture-before-none").is_some());
    assert!(cx.debug_bounds("picture-after").is_some());
    // The diff of a text is as before.
    std::fs::write(root.join("a"), "two\n").expect("write");
    show("a", cx);
    assert!(cx.debug_bounds("picture-after").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

fn png(path: &std::path::Path, side: u32) {
    image::RgbaImage::new(side, side)
        .save(path)
        .expect("picture");
}

#[gpui_kit::test]
fn each_side_of_a_picture_is_zoomed_and_the_pictures_are_among_all_diffs(cx: &mut TestAppContext) {
    let root = scratch("picture-zoom");
    repository(&root);
    png(&root.join("p.png"), 20);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "a picture"]);
    png(&root.join("p.png"), 30);
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_file("p.png".to_owned(), window, cx);
        });
    });
    cx.run_until_parked();
    let zooms = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            [0, 1].map(|side| workbench.diff.zooms[side].scale.is_some())
        })
    };
    assert_eq!(zooms(cx), [false, false]);
    let after = cx.debug_bounds("picture-after").expect("the new one");
    cx.simulate_event(gpui_kit::ScrollEvent {
        position: after.center(),
        delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(40.))),
        modifiers: gpui_kit::Modifiers::control(),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(zooms(cx), [false, true]);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.show_all(window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("among-picture-before").is_some());
    assert!(cx.debug_bounds("among-picture-after").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn all_changes_lists_what_is_only_committed_apart_from_what_is_not(cx: &mut TestAppContext) {
    let root = scratch("all-changes");
    repository(&root);
    git(&root, &["switch", "-qc", "work"]);
    std::fs::write(root.join("done"), "done\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "on the branch"]);
    std::fs::write(root.join("a"), "two\n").expect("write");
    let (view, cx) = window(&root, cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let scope = workbench.branch_scope();
            workbench.pick_scope(scope, None, window, cx);
        });
    });
    cx.run_until_parked();
    let listed = cx.read_entity(&view, |workbench, _| {
        let paths: Vec<&str> = workbench
            .diff
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        (paths.join(" "), workbench.diff.committed.join(" "))
    });
    assert_eq!(listed, ("a done".to_owned(), "done".to_owned()));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_git_graph_asks_before_it_acts_on_a_commit_and_shows_its_changes(cx: &mut TestAppContext) {
    let root = scratch("graph-tab");
    repository(&root);
    git(&root, &["switch", "-qc", "side"]);
    std::fs::write(root.join("b"), "side\n").expect("write");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "of the side"]);
    git(&root, &["switch", "-q", "main"]);
    std::fs::write(root.join("a"), "two\n").expect("write");
    git(&root, &["commit", "-qam", "two"]);
    let (view, cx) = window(&root, cx);
    cx.update(|_, cx| super::super::bind_fixed_keys(cx));
    let open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.open_graph(window, cx));
        });
        cx.run_until_parked();
    };
    open(cx);
    // All branches are shown at first: the two commits of the current one and that of the other.
    assert!(cx.debug_bounds("graph-commit-2").is_some());
    let side = git(&root, &["rev-parse", "side"]);
    let side = orcxide_core::CommitId::new(side.trim()).expect("a name");
    let ask = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.select_commit(side, cx);
                workbench.ask_commit_action(
                    orcxide_core::CommitAction::CherryPick,
                    side,
                    window,
                    cx,
                );
            });
        });
        cx.run_until_parked();
    };
    let subject = || git(&root, &["log", "-1", "--format=%s"]);
    ask(cx);
    assert!(cx.read_entity(&view, |workbench, _| workbench.confirmation.is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(subject().trim(), "two");
    ask(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(subject().trim(), "of the side");
    assert!(cx.debug_bounds("graph-said").is_some());
    // What a commit of another branch changed is shown, and stays shown.
    let older = git(&root, &["rev-parse", "side"]);
    let older = orcxide_core::CommitId::new(older.trim()).expect("a name");
    cx.update(|_, cx| view.update(cx, |workbench, cx| workbench.select_commit(older, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("commit-file-0").is_some());
    let at = cx.debug_bounds("commit-file-0").expect("the file").center();
    cx.simulate_click(at, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    let shown = cx.read_entity(&view, |workbench, _| workbench.diff.scope);
    assert_eq!(shown, orcxide_core::Scope::Commit(older));
    let _ = std::fs::remove_dir_all(&root);
}

fn click_on(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).expect(name).center();
    cx.simulate_click(at, gpui_kit::Modifiers::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_submodule_is_unfolded_and_what_is_inside_is_only_looked_at(cx: &mut TestAppContext) {
    let scratched = scratch("submodule");
    let (origin, root) = (scratched.join("origin"), scratched.join("work"));
    for directory in [&origin, &root] {
        std::fs::create_dir_all(directory).expect("directory");
        repository(directory);
    }
    let url = origin.to_str().expect("path");
    let allowed = "protocol.file.allow=always";
    git(
        &root,
        &["-c", allowed, "submodule", "add", "-q", url, "lib"],
    );
    git(&root, &["commit", "-qm", "two"]);
    std::fs::write(root.join("lib/a"), "changed\n").expect("write");
    let (view, cx) = window(&root, cx);

    // Only what is inside changed: the workspace has nothing to stage or discard, and says so.
    assert!(cx.debug_bounds("submodule-0").is_some());
    assert!(cx.debug_bounds("inside-only-1").is_some());
    assert!(cx.debug_bounds("changed-inside-2").is_none());
    click_on("changed-0", cx);
    assert!(cx.debug_bounds("changed-inside-2").is_some());
    click_on("changed-inside-2", cx);
    let shown = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let review = &view.read(cx).diff;
            let lines = review.shown.iter().flat_map(|shown| &shown.lines);
            let text = lines.map(|line| line.text.clone()).collect::<Vec<_>>();
            (review.chosen.clone(), review.inside, text)
        })
    };
    let (chosen, inside, text) = shown(cx);
    assert_eq!((chosen.as_deref(), inside), (Some("lib/a"), Some(false)));
    assert!(text.contains(&"changed".to_owned()), "{text:?}");
    // Read again, the file inside stays the chosen one.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.read_changes(window, cx));
    });
    cx.run_until_parked();
    assert_eq!(shown(cx).1, Some(false));
    // Folded again, nothing of it is listed.
    click_on("changed-0", cx);
    assert!(cx.debug_bounds("changed-inside-2").is_none());
    let _ = std::fs::remove_dir_all(&scratched);
}

#[gpui_kit::test]
fn too_many_changes_are_cut_off_and_the_folder_is_offered_to_be_ignored(cx: &mut TestAppContext) {
    let root = scratch("huge");
    repository(&root);
    std::fs::create_dir_all(root.join("node_modules")).expect("directory");
    for at in 0..1_005 {
        std::fs::write(root.join(format!("node_modules/{at}")), "x\n").expect("write");
    }
    let (view, cx) = window(&root, cx);
    assert!(cx.debug_bounds("too-many-changes").is_some());
    view.read_with(cx, |this, _| assert_eq!(this.diff.files.len(), 1_000));
    click_on("huge-ignore", cx);
    assert!(cx.debug_bounds("too-many-changes").is_none());
    let ignored = std::fs::read_to_string(root.join(".gitignore")).expect("read");
    assert_eq!(ignored, "node_modules/\n");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_base_that_is_compared_with_is_chosen_for_the_workspace(cx: &mut TestAppContext) {
    let root = scratch("base");
    repository(&root);
    git(&root, &["branch", "older"]);
    std::fs::write(root.join("b"), "two\n").expect("write");
    git(&root, &["add", "b"]);
    git(&root, &["commit", "-qm", "two"]);
    git(&root, &["checkout", "-q", "-b", "topic"]);
    let (view, cx) = window(&root, cx);
    click_on("change-scope", cx);
    click_on("change-base", cx);
    click_on("base-older", cx);
    assert_eq!(
        git(&root, &["config", "branch.topic.orcxidecomparebase"]),
        "older"
    );
    click_on("change-scope", cx);
    click_on("change-base", cx);
    click_on("use-primary-base", cx);
    view.read_with(cx, |this, _| assert!(this.diff.log.said.is_none()));
    assert_eq!(orcxide_core::chosen_base(&root), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_git_graph_shows_the_chosen_branches_and_drops_those_that_are_gone(cx: &mut TestAppContext) {
    let root = scratch("graph-chosen");
    repository(&root);
    git(&root, &["switch", "-qc", "side"]);
    git(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "on the side"],
    );
    git(&root, &["switch", "-q", "main"]);
    for number in 0..orcxide_core::GRAPH_PAGE + 5 {
        let subject = format!("step {number}");
        git(&root, &["commit", "-q", "--allow-empty", "-m", &subject]);
    }
    let (view, cx) = window(&root, cx);
    let open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.open_graph(window, cx));
        });
        cx.run_until_parked();
    };
    let listed =
        |cx: &mut VisualTestContext| view.read_with(cx, |workbench, _| workbench.graph_subjects());
    open(cx);
    // A page is read, and the next one once the end of it is in view.
    assert!(listed(cx).len() >= orcxide_core::GRAPH_PAGE);
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            let chosen = vec!["refs/heads/side".to_owned()];
            workbench.show_history_of(orcxide_core::GraphFilter::Chosen(chosen), cx);
        });
    });
    cx.run_until_parked();
    let subjects = listed(cx);
    assert_eq!(subjects.len(), 2, "{subjects:?}");
    assert_eq!(subjects[0], "on the side");
    // The branch goes away: the choice falls back to what is checked out.
    git(&root, &["branch", "-qD", "side"]);
    open(cx);
    view.read_with(cx, |workbench, _| {
        assert_eq!(
            workbench.graph_filter_of(&root),
            orcxide_core::GraphFilter::Head
        );
    });
}
