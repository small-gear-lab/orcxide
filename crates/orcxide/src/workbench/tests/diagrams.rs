//! Mermaid diagrams in the preview of Markdown, drawn by a stand-in for `mmdc`.

use std::time::{Duration, Instant};

use super::*;
use crate::workbench::file_view::diagrams::Mmdc;

#[gpui_kit::test]
fn a_diagram_of_markdown_is_drawn_and_enlarged(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-mermaid-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let program = root.join("mmdc");
    // Draws a picture of 2 by 2, or says what a wrong source says.
    let script = "#!/bin/sh\ngrep -q wrong \"$2\" && { echo \"nope\" >&2; exit 1; }\nbase64 -d > \"$4\" <<X\n\
                  iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==\n\
                  X\n";
    crate::stand_in::write(&program, script);
    let drawn = root.join("drawn.md");
    std::fs::write(&drawn, "```mermaid\ngraph TD\n  A-->B\n```\n").expect("written");
    let wrong = root.join("wrong.md");
    std::fs::write(&wrong, "```mermaid\nwrong\n```\n").expect("written");
    let (view, cx) = super::workbench(cx);
    cx.update(|_, cx| cx.set_global(Mmdc(program.into_os_string())));

    let show = |file: &std::path::Path, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| workbench.view_file(file, window, cx));
        });
        cx.run_until_parked();
    };
    let until = |selector: &'static str, cx: &mut VisualTestContext| {
        let begun = Instant::now();
        while cx.debug_bounds(selector).is_none() {
            let patient = begun.elapsed() < Duration::from_secs(30);
            assert!(patient, "{selector}");
            std::thread::sleep(Duration::from_millis(20));
            cx.run_until_parked();
        }
    };
    show(&drawn, cx);
    until("markdown-diagram", cx);
    click_selector("markdown-diagram", cx);
    assert!(cx.debug_bounds("lightbox").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("lightbox").is_none());
    click_selector("diagram-expand", cx);
    assert!(cx.debug_bounds("lightbox").is_some());

    show(&wrong, cx);
    until("diagram-error", cx);
    let _ = std::fs::remove_dir_all(&root);
}
