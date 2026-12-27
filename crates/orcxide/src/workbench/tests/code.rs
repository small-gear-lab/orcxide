use std::time::Duration;

use serde_json::json;

use super::*;
use crate::lsp::tests::Fake;

/// What a server says comes through threads of its own.
fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..200 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("never: {what}");
}

fn text(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    cx.read_entity(view, |workbench, cx| {
        workbench.text_in_file(cx).unwrap_or_default()
    })
}

fn at(view: &Entity<Workbench>, cx: &VisualTestContext) -> (String, u32, u32) {
    cx.read_entity(view, |workbench, cx| {
        let (path, line, column) = workbench.cursor_in_file(cx).expect("a file");
        (
            path.file_name().unwrap().to_string_lossy().into_owned(),
            line,
            column,
        )
    })
}

fn open(
    view: &Entity<Workbench>,
    file: &std::path::Path,
    line: u32,
    column: u32,
    cx: &mut VisualTestContext,
) {
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.view_file_at(file, Some(line), Some(column), window, cx);
        });
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn words_of_the_file_are_suggested_without_a_server(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-words-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("a.txt");
    std::fs::write(&file, "alphabet\n").expect("written");
    let (view, cx) = workbench(cx);
    open(&view, &file, 2, 1, cx);
    cx.simulate_input("al");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(text(&view, cx), "alphabet\nalphabet");
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_server_completes_marks_problems_and_leads_to_definitions_that_are_come_back_from(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-lsp-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("a.css");
    let other = root.join("b.ts");
    std::fs::write(&file, "one\n").expect("written");
    std::fs::write(&other, "// 😀\nexport const two = 2\n").expect("written");
    let (view, cx) = workbench(cx);
    let (client, mut server) = Fake::start();
    view.update(cx, |workbench, _| {
        let at = workbench
            .workspace()
            .path
            .clone()
            .unwrap_or_else(|| root.clone());
        workbench.code.serve("a.css", &at, &client);
    });
    server.answer_initialize();
    until(cx, "ready", |_| client.ready());
    open(&view, &file, 2, 1, cx);
    let opened = server.until("textDocument/didOpen");
    let uri = opened["params"]["textDocument"]["uri"].clone();
    assert_eq!(opened["params"]["textDocument"]["languageId"], "css");

    cx.simulate_input("x");
    cx.run_until_parked();
    let asked = server.until("textDocument/completion");
    assert_eq!(
        asked["params"]["position"],
        json!({ "line": 1, "character": 1 })
    );
    server.say(json!({ "id": asked["id"], "result": [{ "label": "xylophone" }] }));
    until(cx, "list", |cx| {
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
        true
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(text(&view, cx), "one\nxylophone");

    let range =
        json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 3 } });
    server.say(json!({
        "method": "textDocument/publishDiagnostics",
        "params": { "uri": uri, "diagnostics": [{ "range": range, "message": "wrong" }] },
    }));
    until(cx, "marked", |cx| {
        view.update(cx, |workbench, cx| {
            workbench.check_file(cx);
            workbench.problems_marked(cx) == ["wrong"]
        })
    });

    cx.simulate_keystrokes("f12");
    cx.run_until_parked();
    let asked = server.until("textDocument/definition");
    let target = crate::browser::address::address(&other.to_string_lossy());
    let range =
        json!({ "start": { "line": 1, "character": 13 }, "end": { "line": 1, "character": 16 } });
    server.say(json!({ "id": asked["id"], "result": [{ "uri": target, "range": range }] }));
    until(cx, "definition", |cx| at(&view, cx).0 == "b.ts");
    assert_eq!(at(&view, cx), ("b.ts".to_owned(), 2, 14));

    cx.simulate_keystrokes("alt-left");
    cx.run_until_parked();
    assert_eq!(at(&view, cx), ("a.css".to_owned(), 2, 10));
    cx.simulate_keystrokes("alt-right");
    cx.run_until_parked();
    assert_eq!(at(&view, cx), ("b.ts".to_owned(), 2, 14));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_symbol_of_the_workspace_is_found_from_quick_open(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-symbol-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.show_workspace(Some(root.clone()), window, cx);
        });
    });
    cx.run_until_parked();
    std::fs::write(root.join("a.rs"), "// first\nfn sought_after() {}\n").expect("written");
    std::fs::write(root.join("b.txt"), "here\n").expect("written");
    open(&view, &root.join("b.txt"), 1, 1, cx);
    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    cx.simulate_input("sought");
    cx.executor().advance_clock(Duration::from_secs(1));
    until(cx, "found", |cx| cx.debug_bounds("choice-0").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(at(&view, cx), ("a.rs".to_owned(), 2, 4));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn without_a_server_definitions_are_peeked_uses_listed_and_the_signature_shown(
    cx: &mut TestAppContext,
) {
    let root = std::env::temp_dir().join(format!("orcxide-navigate-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("a.ts");
    let other = root.join("shapes.ts");
    std::fs::write(&file, "import { area } from './shapes'\narea(2)\n").expect("written");
    std::fs::write(
        &other,
        "// area\nexport function area(side: number) {\n  return side\n}\n",
    )
    .expect("written");
    let (view, cx) = workbench(cx);
    cx.update(|_, cx| super::super::bind_fixed_keys(cx));
    open(&view, &file, 2, 2, cx);
    // Through the import to the declaration.
    cx.simulate_keystrokes("ctrl-shift-f10");
    cx.run_until_parked();
    assert!(cx.debug_bounds("peek-place-0").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(at(&view, cx), ("shapes.ts".to_owned(), 2, 17));
    assert!(cx.debug_bounds("peek").is_none());
    // On the declaration there is nowhere to go: what uses it is listed.
    cx.simulate_keystrokes("f12");
    cx.run_until_parked();
    assert!(cx.debug_bounds("peek-place-0").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("peek").is_none());
    // The parenthesis that is typed brings up how the function is declared, and escape takes it away.
    open(&view, &file, 3, 1, cx);
    cx.simulate_input("area(");
    cx.run_until_parked();
    assert!(cx.debug_bounds("signature").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("signature").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_problems_of_a_json_file_are_counted_listed_and_gone_to(cx: &mut TestAppContext) {
    let root = std::env::temp_dir().join(format!("orcxide-json-ui-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    let schema = r#"{"properties":{"port":{"type":"integer"}}}"#;
    std::fs::write(root.join("s.json"), schema).expect("written");
    let file = root.join("a.json");
    std::fs::write(
        &file,
        "{\n  \"$schema\": \"s.json\",\n  \"port\": \"x\"\n}\n",
    )
    .expect("written");
    let (view, cx) = workbench(cx);
    open(&view, &file, 1, 1, cx);
    until(cx, "counted", |cx| {
        cx.debug_bounds("json-problems").is_some()
    });
    let button = cx.debug_bounds("json-problems").expect("shown");
    cx.simulate_click(button.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    let row = cx.debug_bounds("json-problem-0").expect("listed");
    cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(at(&view, cx), ("a.json".to_owned(), 3, 11));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_editor_in_a_theme_of_its_own_is_drawn_and_typed_in(cx: &mut TestAppContext) {
    use crate::plugins::{EditorTheme, Mode};
    use gpui_kit::component::ActiveTheme as _;

    let root = std::env::temp_dir().join(format!("orcxide-code-theme-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("created");
    let file = root.join("a.txt");
    std::fs::write(&file, "one\n").expect("written");
    let (view, cx) = workbench(cx);
    let app = cx.update(|_, cx| {
        let app = cx.theme().colors.background;
        let both = [Mode::Light, Mode::Dark];
        let other = [Mode::Dark, Mode::Light];
        let chosen = both.into_iter().zip(other);
        let chosen: Vec<_> = chosen
            .map(|(mode, of)| (mode, EditorTheme::BuiltIn(of)))
            .collect();
        crate::look::set_code_colors(cx, &chosen).expect("colors");
        app
    });
    open(&view, &file, 2, 1, cx);
    cx.simulate_input("two");
    cx.run_until_parked();
    assert_eq!(text(&view, cx), "one\ntwo");
    assert_eq!(cx.update(|_, cx| cx.theme().colors.background), app);
    let _ = std::fs::remove_dir_all(&root);
}
