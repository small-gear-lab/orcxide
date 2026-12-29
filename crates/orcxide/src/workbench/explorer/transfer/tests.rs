use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{
    AppContext as _, Entity, ExternalPaths, FileDropEvent, Modifiers, MouseButton, Pixels, Point,
    TestAppContext, VisualTestContext,
};
use orcxide_terminal::SpawnOptions;

use super::Workbench;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::terminal_view::DraggedFile;
use crate::workbench::bind_keys;

/// A trash that keeps what goes into it beside the workspace.
fn trash(path: &Path) -> Result<(), String> {
    let kept = path
        .ancestors()
        .find_map(|above| above.parent().filter(|top| top.join("trash").is_dir()))
        .ok_or("no trash")?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let free = (0..).map(|at| kept.join("trash").join(format!("{name}-{at}")));
    let to = free.into_iter().find(|to| !to.exists()).ok_or("no name")?;
    std::fs::rename(path, to).map_err(|error| error.to_string())
}

struct Places {
    top: PathBuf,
    root: PathBuf,
}

impl Places {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let top = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        for folder in ["workspace", "outside", "trash"] {
            std::fs::create_dir_all(top.join(folder)).expect("directory");
        }
        for (name, content) in files {
            let path = top.join(name);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            std::fs::write(path, content).expect("write");
        }
        let root = top.join("workspace");
        Self { top, root }
    }

    /// What a file below the top holds.
    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.top.join(name)).ok()
    }
}

impl Drop for Places {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

fn open<'a>(
    places: &Places,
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
        working_directory: Some(places.root.clone()),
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
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.trash = trash));
    cx.simulate_keystrokes("ctrl-shift-e");
    cx.run_until_parked();
    (view, cx)
}

fn rows(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| workbench.listed_rows())
}

fn chosen(view: &Entity<Workbench>, cx: &VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| workbench.chosen_paths())
}

fn problem(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| workbench.explorer_state().1)
}

fn asked(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    cx.run_until_parked();
    cx.read_entity(view, |workbench, _| workbench.asked())
}

/// Where the row of `path` is drawn.
fn at(path: &str, view: &Entity<Workbench>, cx: &mut VisualTestContext) -> Point<Pixels> {
    let index = rows(view, cx).iter().position(|row| row == path);
    let index = index.unwrap_or_else(|| panic!("{path} is not listed"));
    let selector: &'static str = format!("entry-{index}").leak();
    cx.debug_bounds(selector).expect("drawn").center()
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, held: Modifiers, cx: &mut VisualTestContext) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, MouseButton::Left, held);
    cx.simulate_mouse_move(to, MouseButton::Left, held);
    cx.simulate_mouse_up(to, MouseButton::Left, held);
    cx.run_until_parked();
}

/// Drop files of another program at a point.
fn drop_outside(paths: &[PathBuf], at: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_event(FileDropEvent::Entered {
        position: at,
        paths: ExternalPaths(paths.iter().cloned().collect()),
    });
    cx.simulate_event(FileDropEvent::Pending { position: at });
    cx.simulate_event(FileDropEvent::Submit { position: at });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn files_of_another_program_are_copied_in_and_what_is_there_is_asked_about(
    cx: &mut TestAppContext,
) {
    let places = Places::new(
        "drop-outside",
        &[
            ("workspace/src/a.rs", "old"),
            ("outside/a.rs", "new"),
            ("outside/pictures/one", "1"),
        ],
    );
    let (view, cx) = open(&places, cx);
    let src = at("src", &view, cx);
    let outside = places.top.join("outside");
    drop_outside(&[outside.join("pictures")], src, cx);
    assert_eq!(asked(&view, cx), None);
    assert_eq!(
        places.read("workspace/src/pictures/one").as_deref(),
        Some("1")
    );
    assert_eq!(chosen(&view, cx), ["src/pictures"]);

    // A name that is taken is asked about, and Cancel is chosen.
    let src = at("src", &view, cx);
    drop_outside(&[outside.join("a.rs")], src, cx);
    let said = asked(&view, cx).expect("asked");
    for wanted in ["“a.rs” already exists here", "cannot be undone"] {
        assert!(said.contains(wanted), "{wanted:?} not in {said:?}");
    }
    cx.simulate_keystrokes("enter");
    assert_eq!(places.read("workspace/src/a.rs").as_deref(), Some("old"));
    assert_eq!(places.read("workspace/src/a copy.rs"), None);

    drop_outside(&[outside.join("a.rs")], src, cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/src/a.rs").as_deref(), Some("old"));
    assert_eq!(
        places.read("workspace/src/a copy.rs").as_deref(),
        Some("new")
    );

    drop_outside(&[outside.join("a.rs")], src, cx);
    cx.simulate_keystrokes("tab tab enter");
    cx.run_until_parked();
    assert_eq!(problem(&view, cx), None);
    assert_eq!(places.read("workspace/src/a.rs").as_deref(), Some("new"));
    assert_eq!(places.read("trash/a.rs-0").as_deref(), Some("old"));
    assert_eq!(places.read("outside/a.rs").as_deref(), Some("new"));
}

#[gpui_kit::test]
fn rows_are_chosen_together_moved_copied_and_undone(cx: &mut TestAppContext) {
    let places = Places::new(
        "drag-tree",
        &[
            ("workspace/a", "a"),
            ("workspace/b", "b"),
            ("workspace/c", "c"),
            ("workspace/into/c", "other c"),
        ],
    );
    let (view, cx) = open(&places, cx);
    let a = at("a", &view, cx);
    cx.simulate_click(a, Modifiers::default());
    let b = at("b", &view, cx);
    cx.simulate_click(b, Modifiers::control());
    assert_eq!(chosen(&view, cx), ["a", "b"]);

    // Dragging one of the chosen rows moves them all.
    let (b, into) = (at("b", &view, cx), at("into", &view, cx));
    drag(b, into, Modifiers::default(), cx);
    assert_eq!(asked(&view, cx), None);
    assert_eq!(places.read("workspace/into/a").as_deref(), Some("a"));
    assert_eq!(places.read("workspace/into/b").as_deref(), Some("b"));
    assert_eq!(places.read("workspace/a"), None);
    assert_eq!(chosen(&view, cx), ["into/a", "into/b"]);

    // Each move is a step of its own.
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/a").as_deref(), Some("a"));
    assert_eq!(places.read("workspace/b").as_deref(), Some("b"));
    cx.simulate_keystrokes("ctrl-shift-z");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/into/a").as_deref(), Some("a"));
    cx.simulate_keystrokes("ctrl-y");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/into/b").as_deref(), Some("b"));

    // Undo writes over nothing.
    std::fs::write(places.root.join("b"), "new b").expect("write");
    cx.simulate_keystrokes("ctrl-z");
    let why = problem(&view, cx).expect("refused");
    assert!(why.contains("already exists"), "{why}");
    assert_eq!(places.read("workspace/b").as_deref(), Some("new b"));
    assert_eq!(places.read("workspace/into/b").as_deref(), Some("b"));

    // A move onto a name that is taken asks; Replace trashes what is there.
    let (c, into) = (at("c", &view, cx), at("into", &view, cx));
    drag(c, into, Modifiers::default(), cx);
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("“c” already exists here"), "{said:?}");
    cx.simulate_keystrokes("tab tab enter");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/into/c").as_deref(), Some("c"));
    assert_eq!(places.read("workspace/c"), None);
    assert_eq!(places.read("trash/c-0").as_deref(), Some("other c"));
    // What was replaced cannot be undone, nor what was before it.
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/into/c").as_deref(), Some("c"));
    assert_eq!(places.read("workspace/into/a").as_deref(), Some("a"));

    // With Ctrl held it is a copy, here under the name of one.
    let (a, into) = (at("into/a", &view, cx), at("into", &view, cx));
    drag(a, into, Modifiers::control(), cx);
    assert_eq!(asked(&view, cx), None);
    assert_eq!(places.read("workspace/into/a copy").as_deref(), Some("a"));
    assert_eq!(places.read("workspace/into/a").as_deref(), Some("a"));
}

#[gpui_kit::test]
fn a_range_is_deleted_at_once_and_files_come_back_by_undo(cx: &mut TestAppContext) {
    let places = Places::new(
        "delete-many",
        &[
            ("workspace/a", "a"),
            ("workspace/b", "b"),
            ("workspace/c", "c"),
        ],
    );
    let (view, cx) = open(&places, cx);
    let a = at("a", &view, cx);
    cx.simulate_click(a, Modifiers::default());
    cx.simulate_keystrokes("shift-down");
    assert_eq!(chosen(&view, cx), ["a", "b"]);
    let c = at("c", &view, cx);
    cx.simulate_click(c, Modifiers::shift());
    assert_eq!(chosen(&view, cx), ["a", "b", "c"]);
    cx.simulate_keystrokes("ctrl-alt-shift-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("a\nb\nc"));

    cx.simulate_keystrokes("delete");
    let said = asked(&view, cx).expect("asked");
    assert!(said.contains("Delete 3 items?"), "{said:?}");
    cx.simulate_keystrokes("enter");
    assert_eq!(places.read("workspace/a").as_deref(), Some("a"));
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(rows(&view, cx), [] as [String; 0]);
    assert_eq!(places.read("trash/b-0").as_deref(), Some("b"));

    for _ in 0..3 {
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
    }
    assert_eq!(rows(&view, cx), ["a", "b", "c"]);
    assert_eq!(places.read("workspace/c").as_deref(), Some("c"));
    // Redo does not take what was written since.
    std::fs::write(places.root.join("a"), "changed").expect("write");
    cx.simulate_keystrokes("ctrl-shift-z");
    let why = problem(&view, cx).expect("refused");
    assert!(why.contains("changed since"), "{why}");
    assert_eq!(places.read("workspace/a").as_deref(), Some("changed"));
}

#[gpui_kit::test]
fn a_new_file_is_unmade_only_while_it_is_empty(cx: &mut TestAppContext) {
    let places = Places::new("undo-new", &[("workspace/z", "z")]);
    let (view, cx) = open(&places, cx);
    let z = at("z", &view, cx);
    cx.simulate_click(z, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-f10 enter");
    cx.run_until_parked();
    cx.simulate_input("new");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let row = at("new", &view, cx);
    cx.simulate_click(row, Modifiers::default());
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/new"), None);
    cx.simulate_keystrokes("ctrl-y");
    cx.run_until_parked();
    assert_eq!(places.read("workspace/new").as_deref(), Some(""));
    std::fs::write(places.root.join("new"), "typed").expect("write");
    cx.simulate_keystrokes("ctrl-z");
    let why = problem(&view, cx).expect("refused");
    assert!(why.contains("is kept"), "{why}");
    assert_eq!(places.read("workspace/new").as_deref(), Some("typed"));
}

#[gpui_kit::test]
fn a_folder_that_is_dragged_over_unfolds(cx: &mut TestAppContext) {
    let places = Places::new(
        "unfold",
        &[("workspace/folder/in", "in"), ("workspace/z", "z")],
    );
    let (view, cx) = open(&places, cx);
    let (z, folder) = (at("z", &view, cx), at("folder", &view, cx));
    cx.simulate_mouse_down(z, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(folder, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(folder, MouseButton::Left, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    assert_eq!(rows(&view, cx), ["folder", "folder/in", "z"]);
    cx.simulate_mouse_up(folder, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(places.read("workspace/folder/z").as_deref(), Some("z"));
}

#[gpui_kit::test]
fn a_file_let_go_on_the_tabs_opens_there_and_one_on_a_terminal_does_not(cx: &mut TestAppContext) {
    let places = Places::new(
        "drop-on-editor",
        &[("workspace/a.txt", "a"), ("workspace/folder/in", "in")],
    );
    let (view, cx) = open(&places, cx);
    let shown = |cx: &VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            let files = workbench.files.iter();
            files
                .map(|file| (file.path.clone(), file.preview))
                .collect::<Vec<_>>()
        })
    };
    let group = cx.read_entity(&view, |workbench, _| {
        workbench.workspace().groups.focused_id()
    });
    let part = |name: &str| -> &'static str { format!("{name}-{group}").leak() };
    let strip = cx
        .debug_bounds(part("tab-rest"))
        .expect("the strip")
        .center();

    // A folder is left out.
    let folder = at("folder", &view, cx);
    drag(folder, strip, Modifiers::default(), cx);
    assert_eq!(shown(cx).len(), 0);
    // The terminal takes the path instead of the editor.
    let body = cx
        .debug_bounds(part("group-body"))
        .expect("the body")
        .center();
    let file = at("a.txt", &view, cx);
    drag(file, body, Modifiers::default(), cx);
    assert_eq!(shown(cx).len(), 0);

    let file = at("a.txt", &view, cx);
    drag(file, strip, Modifiers::default(), cx);
    assert_eq!(shown(cx), [(places.root.join("a.txt"), false)]);
    // On the editor too, also from another program.
    let other = places.top.join("outside/b.txt");
    std::fs::write(&other, "b").expect("write");
    let body = cx
        .debug_bounds(part("group-body"))
        .expect("the body")
        .center();
    drop_outside(std::slice::from_ref(&other), body, cx);
    assert_eq!(shown(cx).last(), Some(&(other.clone(), false)));
}

#[test]
fn the_list_moves_faster_the_nearer_the_pointer_is_to_an_edge() {
    use super::edge_step;
    assert_eq!(edge_step(100., 400.), None);
    assert_eq!(edge_step(0., 400.), Some(-10.25));
    assert_eq!(edge_step(376., 400.), Some(5.75));
}

#[test]
fn one_file_can_be_dragged_out_and_neither_a_folder_nor_several() {
    let root = std::env::temp_dir().join(format!("orcxide-drag-out-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("directory");
    let file = root.join("a.txt");
    std::fs::write(&file, "a").expect("write");
    let dragged = |path: &Path, chosen: Option<&[PathBuf]>| {
        let chosen = chosen.map(Into::into);
        let path = path.to_owned();
        DraggedFile { path, chosen }.outside().is_some()
    };
    assert!(dragged(&file, None));
    assert!(!dragged(&root, None));
    assert!(!dragged(&file, Some(&[file.clone(), root.clone()])));
    std::fs::remove_dir_all(&root).expect("remove");
}
