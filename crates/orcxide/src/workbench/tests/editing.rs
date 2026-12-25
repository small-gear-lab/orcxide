use std::time::Duration;

use super::*;
use crate::config::{EditorConfig, MarkdownView};
use crate::workbench::side::Side;

fn set(view: &Entity<Workbench>, config: EditorConfig, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_editing(config, window, cx);
        });
    });
    cx.run_until_parked();
}

fn git(root: &std::path::Path, arguments: &[&str]) {
    let done = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Ada",
            "-c",
            "user.email=ada@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(arguments)
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git");
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

fn repository(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("created");
    std::fs::write(root.join("src/a.md"), "one\ntwo\n").expect("written");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "first"]);
    root
}

#[gpui_kit::test]
fn the_settings_of_the_editor_take_effect(cx: &mut TestAppContext) {
    let root = repository("editing");
    let file = root.join("src/a.md");
    let (view, cx) = workbench(cx);
    let config = EditorConfig {
        markdown_default_view: MarkdownView::Source,
        inline_blame: true,
        autosave_delay_ms: 3000.0,
        font_size: 20.0,
        font_weight: 700.0,
        ..EditorConfig::default()
    };
    set(&view, config.clone(), cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_autosave(true);
            workbench.view_file(&file, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&view, |workbench, _| workbench.shows_source()));
    assert!(cx.debug_bounds("minimap").is_none());

    // Who changed the line of the cursor comes from git, which runs beside the window.
    for _ in 0..200 {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        if cx.debug_bounds("status-blame").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(cx.debug_bounds("inline-blame").is_some());

    // Saved after the delay, not before.
    cx.simulate_input("new ");
    cx.run_until_parked();
    let read = || std::fs::read_to_string(&file).expect("read");
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(read(), "one\ntwo\n");
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(read(), "new one\ntwo\n");

    // The diff of all files has its tree once that is asked for.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(root.clone()), window, cx);
            workbench.toggle_side(Side::Changes, window, cx);
        });
    });
    cx.run_until_parked();
    set(
        &view,
        EditorConfig {
            diff_file_tree: true,
            ..config
        },
        cx,
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| workbench.show_all(window, cx));
    });
    for _ in 0..200 {
        cx.run_until_parked();
        if cx.debug_bounds("diff-file-0").is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(cx.debug_bounds("diff-file-0").is_some());
    let _ = std::fs::remove_dir_all(&root);
}
