//! The filter of the past sessions finds what was said anywhere in one.

use std::fs;
use std::time::Duration;

use gpui_kit::{AppContext as _, TestAppContext};

use super::workbench;

#[gpui_kit::test]
fn the_filter_finds_words_past_what_the_list_keeps(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-past-words-{}", std::process::id()));
    let project = root.join("claude/projects/p");
    fs::create_dir_all(&project).expect("directory");
    let record = |text: &str| {
        format!(
            r#"{{"type":"user","cwd":"/work/app","message":{{"role":"user","content":"{text}"}}}}"#
        ) + "\n"
    };
    // The word is said first, and the list keeps only the end of a long conversation.
    let mut long = record("zeppelin");
    for _ in 0..2000 {
        long += &record(&"filler ".repeat(12));
    }
    fs::write(project.join("long.jsonl"), long).expect("session");

    let (view, cx) = workbench(cx);
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.session_roots = Some(orcxide_core::Roots::under(&root));
            this.open_past(window, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            let filter = this.past.as_ref().expect("panel").filter.clone();
            filter.update(cx, |filter, cx| filter.set_value("zeppelin", window, cx));
            this.search_past(cx);
        });
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let found = cx.read_entity(&view, |this, _| {
        let past = this.past.as_ref().expect("panel");
        past.full.1.contains_key("long")
    });
    assert!(found);
    let _ = fs::remove_dir_all(&root);
}
