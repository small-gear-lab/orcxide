//! The Checks panel, with a script in the place of `gh`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use crate::backend::Backend;
use crate::config::FontConfig;
use crate::workbench::side::Side;
use crate::workbench::{Workbench, bind_keys};

/// Answers as `gh` would, and notes what it was asked. It has a pull request once `made` is there.
const GH: &str = r#"
here=$(dirname "$0")
printf '%s\n' "$*" >> "$here/asked"
case "$*" in
  "pr view"*)
    [ -e "$here/made" ] || { echo 'no pull requests found for branch "topic"' >&2; exit 1; }
    cat <<'END'
{"title":"Greet the world","state":"OPEN","isDraft":false,"url":"https://github.com/o/n/pull/7",
 "author":{"login":"a"},"comments":[],"reviews":[],
 "statusCheckRollup":[{"name":"build","conclusion":"FAILURE",
   "detailsUrl":"https://github.com/o/n/actions/runs/1/job/22"}]}
END
    ;;
  *reviewThreads*)
    cat <<'END'
{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"id":"T1","isResolved":false,
 "path":"src/main.rs","line":2,"comments":{"nodes":[{"databaseId":5,"author":{"login":"r"},
 "body":"Say more."}]}}]}}}}}
END
    ;;
  *actions/jobs/22/logs) echo 'error: it broke' ;;
  *actions/jobs/22) echo '{"id":22,"conclusion":"failure","steps":[{"name":"test","conclusion":"failure"}]}' ;;
  *check-runs/22) echo '{"conclusion":"failure","output":{"annotations_count":0}}' ;;
  *resolveReviewThread*) echo '{}' ;;
  "repo view"*) echo '{"url":"https://github.com/o/n","defaultBranchRef":{"name":"main"}}' ;;
  "pr create"*) : > "$here/made"; echo 'https://github.com/o/n/pull/7' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

fn git(directory: &Path, arguments: &[&str]) {
    let done = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(arguments)
        .current_dir(directory)
        .output()
        .expect("git");
    assert!(done.status.success(), "{done:?}");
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

fn confirm(view: &Entity<Workbench>, cx: &mut VisualTestContext) {
    wait(cx, "a question", |cx| {
        view.read_with(cx, |workbench, _| workbench.confirmation.is_some())
    });
    click("send", cx);
}

fn scratch() -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-checks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repository")).expect("directory");
    std::fs::write(root.join("gh"), GH).expect("script");
    git(&root.join("repository"), &["init", "-q", "-b", "topic"]);
    git(
        &root.join("repository"),
        &["commit", "-q", "--allow-empty", "-m", "Greet the world"],
    );
    root
}

#[gpui_kit::test]
fn a_pull_request_is_made_read_and_its_conversation_resolved(cx: &mut TestAppContext) {
    let root = scratch();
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
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    // Without a pull request, one is offered; nothing is sent before that is agreed to.
    click("checks-new", cx);
    click("checks-draft", cx);
    click("checks-create", cx);
    assert!(!asked(&root).contains("pr create"));
    confirm(&view, cx);
    wait(cx, "made", |cx| cx.debug_bounds("checks-title").is_some());
    let said = asked(&root);
    assert!(said.contains("pr create --repo=github.com/o/n --title=Greet the world"));
    assert!(said.contains("--base=main --head=topic --draft"), "{said}");

    click("check-0", cx);
    wait(cx, "the log", |cx| cx.debug_bounds("check-log").is_some());

    click("resolve-0", cx);
    assert!(!asked(&root).contains("resolveReviewThread"));
    confirm(&view, cx);
    wait(cx, "resolved", |_| {
        asked(&root).contains("resolveReviewThread(input: { threadId: $threadId })")
    });
    assert!(asked(&root).contains("threadId=T1"));

    // While it is shown in the active window it is asked about again as time goes by.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let views = || asked(&root).matches("pr view").count();
    let before = views();
    cx.executor().advance_clock(super::AGAIN);
    wait(cx, "asked again", |_| views() > before);
    let _ = std::fs::remove_dir_all(&root);
}
