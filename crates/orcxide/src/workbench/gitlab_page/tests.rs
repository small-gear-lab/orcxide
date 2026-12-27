//! The page of GitLab, with a script in the place of `glab`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use super::actions::edit_of;
use crate::backend::Backend;
use crate::config::FontConfig;
use crate::github::hosted::item::{Change, Detail, Reference};
use crate::workbench::{Overlay, Workbench, bind_keys};

/// Answers as `glab` would, and notes what it was asked and what it was told on its standard input.
const GLAB: &str = r#"
here=$(dirname "$0")
printf '%s\n' "$*" >> "$here/asked"
case "$*" in
  *"--input -"*) cat >> "$here/asked"; echo >> "$here/asked"; echo '{"web_url":"https://gitlab.test/g/n/-/issues/9"}' ;;
  "mr merge"*) : > "$here/merged" ;;
  *merge_requests/5/discussions*)
    echo '[{"id":"ab12","notes":[{"author":{"username":"r"},"body":"Say more.","resolvable":true,"resolved":false,
      "position":{"new_path":"src/main.rs","new_line":2}}]},
      {"id":"cd34","notes":[{"system":true,"body":"added 1 commit"}]}]' ;;
  *merge_requests/5/diffs*)
    printf '%s\n' '[{"old_path":"src/main.rs","new_path":"src/main.rs","diff":"@@ -1,1 +1,2 @@\n a\n+b\n"}]' ;;
  *members/all*) echo '[{"id":7,"username":"ann"},{"id":8,"username":"bo"}]' ;;
  *merge_requests/5/award_emoji*)
    echo '[{"id":41,"name":"heart","user":{"username":"me"}},{"id":42,"name":"heart","user":{"username":"bo"}}]' ;;
  "api --hostname gitlab.test user") echo '{"id":1,"username":"me"}' ;;
  *merge_requests/5/approvals) echo '{"approved_by":[],"approvals_required":1,"approvals_left":1}' ;;
  *merge_requests/5)
    state=opened; [ -e "$here/merged" ] && state=merged
    echo "{\"title\":\"Greet the world\",\"description\":\"Hello.\",\"state\":\"$state\",\"sha\":\"abc123\",
      \"labels\":[\"bug\"],\"assignees\":[{\"id\":8,\"username\":\"bo\"}],
      \"diff_refs\":{\"base_sha\":\"b0\",\"start_sha\":\"50\",\"head_sha\":\"abc123\"},\"source_branch\":\"topic\",\"target_branch\":\"main\",
      \"head_pipeline\":{\"id\":11,\"status\":\"failed\"}}" ;;
  *pipelines/11/jobs*) echo '[{"id":21,"name":"unit","stage":"test","status":"failed"}]' ;;
  *jobs/21/trace) echo 'error: it broke' ;;
  *"todos?"*) echo '[{"action_name":"review_requested","target_type":"MergeRequest",
      "target":{"iid":5,"title":"Greet the world"},"target_url":"https://gitlab.test/g/n/-/merge_requests/5",
      "project":{"path_with_namespace":"g/n"},"author":{"username":"r"}}]' ;;
  *"merge_requests?page=1"*)
    echo '[{"iid":5,"title":"Greet the world","state":"opened","web_url":"https://gitlab.test/g/n/-/merge_requests/5"}]' ;;
  *"issues?page=1"*) echo '[]' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

fn git(directory: &Path, arguments: &[&str]) {
    let done = std::process::Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .status();
    assert!(done.expect("git").success());
}

fn wait(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wait until it is shown, and click it.
fn click(selector: &'static str, cx: &mut VisualTestContext) {
    wait(cx, selector, |cx| cx.debug_bounds(selector).is_some());
    let at = cx.debug_bounds(selector).expect("shown").center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

fn asked(root: &Path) -> String {
    std::fs::read_to_string(root.join("asked")).unwrap_or_default()
}

/// Agree to the question, having seen that nothing was sent before.
fn confirm(root: &Path, unsent: &str, view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    wait(cx, "a question", |cx| {
        view.read_with(cx, |workbench, _| workbench.confirmation.is_some())
    });
    assert!(!asked(root).contains(unsent), "{unsent} was sent unasked");
    click("send", cx);
    wait(cx, unsent, |_| asked(root).contains(unsent));
}

/// As [`confirm`], of what is sent without a question, as in Orca.
fn sent(root: &Path, written: &str, view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    wait(cx, written, |_| asked(root).contains(written));
    assert!(view.read_with(cx, |workbench, _| workbench.confirmation.is_none()));
}

fn scratch(name: &str) -> PathBuf {
    let id = std::process::id();
    let root = std::env::temp_dir().join(format!("orcxide-gitlab-{name}-{id}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repository")).expect("directory");
    std::fs::write(root.join("glab"), GLAB).expect("script");
    let repository = root.join("repository");
    git(&repository, &["init", "-q", "-b", "topic"]);
    git(
        &repository,
        &["remote", "add", "origin", "git@gitlab.test:g/n.git"],
    );
    root
}

fn shown<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    // The PTY is read on a real thread.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::terminal_view::bind_keys(cx);
        bind_keys(cx);
    });
    let options = SpawnOptions {
        environment: Vec::new(),
        command: Some(("sh".to_owned(), Vec::new())),
        working_directory: Some(root.join("repository")),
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
    let script = root.join("glab").to_string_lossy().into_owned();
    let repository = root.join("repository");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.glab_program = vec!["sh".to_owned(), script];
            workbench.overlay = Some(Overlay::Tasks);
            workbench.tasks.repository = Some(repository);
            workbench.list_tasks(window, cx);
        });
    });
    (view, cx)
}

#[gpui_kit::test]
fn a_merge_request_is_read_and_acted_on_only_once_agreed(cx: &mut TestAppContext) {
    let root = scratch("page");
    let (view, cx) = shown(cx, &root);
    click("task-show-0", cx);
    wait(cx, "read", |cx| cx.debug_bounds("gitlab-title").is_some());
    view.read_with(cx, |workbench, _| {
        let page = workbench.review.gitlab.as_ref().expect("page");
        let detail = page.detail.as_ref().expect("read");
        assert_eq!(detail.problems, Vec::<String>::new());
        assert_eq!(detail.files.len(), 1);
    });

    click("gitlab-pipeline", cx);
    click("gitlab-log-0", cx);
    wait(cx, "the log", |cx| {
        cx.debug_bounds("gitlab-job-log").is_some()
    });
    click("gitlab-retry-0", cx);
    sent(&root, "jobs/21/retry", &view, cx);

    click("gitlab-conversation", cx);
    click("gitlab-resolve-0", cx);
    sent(&root, r#"{"resolved":true}"#, &view, cx);

    click("gitlab-description", cx);
    click("gitlab-edit", cx);
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let lines: Vec<_> = workbench.review.lines.iter().collect();
            let title = lines
                .iter()
                .find(|(_, input)| input.read(cx).value() == "Greet the world");
            let input = title.expect("the title").1.clone();
            input.update(cx, |input, cx| input.set_value("Greet all", window, cx));
        });
    });
    click("gitlab-save", cx);
    confirm(&root, r#"{"title":"Greet all"}"#, &view, cx);

    click("gitlab-approve", cx);
    sent(
        &root,
        "mr approve 5 --repo=https://gitlab.test/g/n",
        &view,
        cx,
    );

    click("gitlab-merge", cx);
    confirm(
        &root,
        "mr merge 5 --repo=https://gitlab.test/g/n --yes --sha=abc123",
        &view,
        cx,
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_merge_request_is_given_reacted_to_commented_and_squashed_once_agreed(cx: &mut TestAppContext) {
    let root = scratch("changes");
    let (view, cx) = shown(cx, &root);
    click("task-show-0", cx);
    wait(cx, "read", |cx| cx.debug_bounds("gitlab-title").is_some());

    click("gitlab-award-5", cx);
    sent(
        &root,
        "--method DELETE projects/g%2Fn/merge_requests/5/award_emoji/41",
        &view,
        cx,
    );

    // The first member is not assigned, so choosing them adds them to who is.
    click("gitlab-assignees", cx);
    cx.simulate_keystrokes("down enter");
    sent(&root, r#"{"assignee_ids":[8,7]}"#, &view, cx);

    click("gitlab-files", cx);
    let added = view.read_with(cx, |workbench, _| {
        let page = workbench.review.gitlab.as_ref().expect("page");
        let lines = &page.detail.as_ref().expect("read").files[0].1;
        lines
            .iter()
            .position(|line| line.old.is_none() && line.new.is_some())
            .expect("an added line")
    });
    click(
        Box::leak(format!("gitlab-line-{added}").into_boxed_str()),
        cx,
    );
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            let texts = &workbench.review.texts;
            let field = texts.iter().find(|(key, _)| {
                matches!(key, crate::workbench::write::Field::Gitlab(name) if name.starts_with("line:"))
            });
            let input = field.expect("the field").1.clone();
            input.update(cx, |input, cx| input.set_value("why b?", window, cx));
        });
    });
    click("gitlab-line-send", cx);
    sent(&root, r#""new_line":2"#, &view, cx);
    let told = asked(&root);
    assert!(told.contains(r#""head_sha":"abc123""#), "{told}");
    assert!(!told.contains(r#""old_line""#), "{told}");

    click("gitlab-squash", cx);
    confirm(&root, "--yes --squash --sha=abc123", &view, cx);
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn to_dos_are_listed_and_open_what_they_are_about(cx: &mut TestAppContext) {
    let root = scratch("todos");
    let (view, cx) = shown(cx, &root);
    click("tasks-todos", cx);
    click("todo-show-0", cx);
    wait(cx, "read", |cx| cx.debug_bounds("gitlab-title").is_some());
    let at = view.read_with(cx, |workbench, _| {
        workbench.review.gitlab.as_ref().map(|page| page.reference)
    });
    let wanted = Reference {
        merge_request: true,
        number: 5,
    };
    assert_eq!(at, Some(wanted));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn only_what_was_changed_is_saved() {
    let detail = Detail {
        title: "t".to_owned(),
        body: "b".to_owned(),
        labels: vec!["a".to_owned(), "b".to_owned()],
        ..Detail::default()
    };
    assert_eq!(edit_of(&detail, " t ", "b", "a, b"), None);
    assert_eq!(
        edit_of(&detail, "t", "new", "b, c"),
        Some(Change::Edit {
            title: None,
            body: Some("new".to_owned()),
            add: vec!["c".to_owned()],
            remove: vec!["a".to_owned()],
        })
    );
}
