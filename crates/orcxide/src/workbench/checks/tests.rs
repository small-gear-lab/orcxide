//! The Checks panel, with a script in the place of `gh`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::{Entity, Modifiers, TestAppContext, VisualTestContext};
use orcxide_terminal::SpawnOptions;

use crate::backend::Backend;
use crate::config::{FontConfig, SourceControlConfig};
use crate::github::items::Act;
use crate::workbench::side::Side;
use crate::workbench::write::Field;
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
  *check-runs/22/annotations*) echo '[{"path":"src/main.rs","start_line":2,"annotation_level":"failure","message":"broke here"}]' ;;
  *check-runs/22) echo '{"conclusion":"failure","output":{"annotations_count":1}}' ;;
  *resolveReviewThread*) echo '{}' ;;
  *"--method POST"*) echo '{}' ;;
  *"--method PATCH"*) cat >> "$here/given"; echo '{}' ;;
  "pr merge"*) ;;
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

fn scratch(name: &str) -> PathBuf {
    let id = std::process::id();
    let root = std::env::temp_dir().join(format!("orcxide-checks-{name}-{id}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repository")).expect("directory");
    std::fs::write(root.join("gh"), GH).expect("script");
    git(&root.join("repository"), &["init", "-q", "-b", "topic"]);
    git(
        &root.join("repository"),
        &["commit", "-q", "--allow-empty", "-m", "Greet the world"],
    );
    // What a new pull request is pushed to, in place of the server.
    git(&root, &["init", "-q", "--bare", "pushed.git"]);
    let bare = root.join("pushed.git").to_string_lossy().into_owned();
    git(
        &root.join("repository"),
        &["remote", "add", "origin", &bare],
    );
    root
}

/// A window whose terminal is at `directory`.
fn shown_at<'a>(
    cx: &'a mut TestAppContext,
    directory: &Path,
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
        working_directory: Some(directory.to_path_buf()),
    };
    cx.add_window_view(|window, cx| {
        Workbench::new(
            options,
            Backend::Local(None),
            FontConfig::default(),
            window,
            cx,
        )
    })
}

#[gpui_kit::test]
fn a_pull_request_is_made_read_and_its_conversation_resolved(cx: &mut TestAppContext) {
    let root = scratch("github");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    // Without a pull request, one is offered; as in Orca, it is made at once, the branch pushed first.
    click("checks-new", cx);
    click("checks-draft", cx);
    assert!(!root.join("pushed.git/refs/heads/topic").exists());
    click("checks-create", cx);
    wait(cx, "made", |cx| cx.debug_bounds("checks-title").is_some());
    assert!(root.join("pushed.git/refs/heads/topic").exists());
    let said = asked(&root);
    assert!(said.contains("pr create --repo=github.com/o/n --title=Greet the world"));
    assert!(said.contains("--base=main --head=topic --draft"), "{said}");

    click("check-0", cx);
    wait(cx, "the log", |cx| cx.debug_bounds("check-log").is_some());
    assert!(cx.debug_bounds("annotation-0").is_some());
    assert!(cx.debug_bounds("check-log-copy").is_some());
    // A broken check has a button of its own for an agent.
    assert!(cx.debug_bounds("check-fix-0").is_some());

    // The conversation of a person is not among those of bots.
    assert!(cx.debug_bounds("thread-0").is_some());
    click("comments-bots", cx);
    assert!(cx.debug_bounds("thread-0").is_none());
    click("comments-humans", cx);
    assert!(cx.debug_bounds("thread-0").is_some());

    click("resolve-0", cx);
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

#[gpui_kit::test]
fn a_comment_of_a_bot_is_said_to_be_one(cx: &mut TestAppContext) {
    let root = scratch("bot-badge");
    std::fs::write(root.join("made"), "").expect("write");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let gh = root.join("gh").to_string_lossy().into_owned();
    // The threads are answered here, the rest by the stand-in of the others.
    let script = root.join("gh-bots").to_string_lossy().into_owned();
    let said = |id: u32, login: &str| {
        format!(r#"{{"databaseId":{id},"author":{{"login":"{login}"}},"body":"x"}}"#)
    };
    let threads = format!(
        r#"{{"data":{{"repository":{{"pullRequest":{{"reviewThreads":{{"nodes":[{{"id":"T1","isResolved":false,"path":"a","line":1,"comments":{{"nodes":[{},{}]}}}}]}}}}}}}}}}"#,
        said(1, "ann"),
        said(2, "renovate[bot]"),
    );
    let answers = format!(
        "case \"$*\" in\n*reviewThreads*) cat <<'EOF'\n{threads}\nEOF\n;;\n*) exec sh '{gh}' \"$@\";;\nesac\n"
    );
    std::fs::write(&script, answers).expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    wait(cx, "shown", |cx| cx.debug_bounds("thread-0").is_some());
    assert!(cx.debug_bounds("bot-thread-0-0").is_none(), "a person");
    assert!(cx.debug_bounds("bot-thread-0-1").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn an_image_pasted_into_a_comment_is_uploaded_and_linked(cx: &mut TestAppContext) {
    let root = scratch("images");
    std::fs::write(root.join("made"), "").expect("write");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let gh = root.join("gh").to_string_lossy().into_owned();
    // What uploads is answered here, the rest by the stand-in of the others.
    let script = root.join("gh-images").to_string_lossy().into_owned();
    let answers = format!(
        "case \"$*\" in\n*user-attachments/assets*) cat >/dev/null; \
         echo '{{\"url\":\"https://github.com/user-attachments/assets/1\"}}';;\n\
         *repos/o/n) echo '{{\"id\":7}}';;\n*) exec sh '{gh}' \"$@\";;\nesac\n"
    );
    std::fs::write(&script, answers).expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    wait(cx, "shown", |cx| {
        cx.debug_bounds("checks-comment-add").is_some()
    });
    click("checks-comment-add", cx);
    cx.run_until_parked();
    let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![1, 2, 3]);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&picture));
    cx.simulate_keystrokes("ctrl-v");
    wait(cx, "linked", |cx| {
        view.read_with(cx, |this, cx| {
            this.review.texts.values().any(|field| {
                field.read(cx).value()
                    == "![image.png](<https://github.com/user-attachments/assets/1>)"
            })
        })
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_pull_request_is_run_again_at_once_and_renamed_and_merged_once_agreed(cx: &mut TestAppContext) {
    let root = scratch("actions");
    std::fs::write(root.join("made"), "").expect("write");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    wait(cx, "shown", |cx| cx.debug_bounds("checks-rerun").is_some());
    let question = |cx: &mut VisualTestContext| {
        wait(cx, "a question", |cx| {
            view.read_with(cx, |this, _| this.asked().is_some())
        });
        view.read_with(cx, |this, _| this.asked().unwrap_or_default())
    };
    // As in Orca, checks are run again without a question.
    view.update_in(cx, |this, window, cx| this.ask_rerun(true, window, cx));
    wait(cx, "failed ones run again", |_| {
        asked(&root).contains("--method POST repos/o/n/actions/runs/1/rerun-failed-jobs")
    });
    view.update_in(cx, |this, window, cx| this.ask_rerun(false, window, cx));
    wait(cx, "run again", |_| {
        asked(&root).contains("--method POST repos/o/n/actions/runs/1/rerun\n")
    });

    click("checks-rename", cx);
    cx.update(|window, cx| {
        let field = view.update(cx, |this, cx| {
            let target = this.panel_target().expect("a pull request");
            this.line_field(Field::PullTitle(target), window, cx)
        });
        field.update(cx, |input, cx| input.set_value("Better", window, cx));
    });
    click("checks-rename-save", cx);
    let said = question(cx);
    assert!(
        said.contains("Greet the world") && said.contains("Better"),
        "{said}"
    );
    assert!(!asked(&root).contains("--method PATCH"));
    click("send", cx);
    wait(cx, "renamed", |_| {
        root.join("repository/given").exists() || root.join("given").exists()
    });

    view.update_in(cx, |this, window, cx| {
        let target = this.panel_target().expect("a pull request");
        let directory = this.checks.directory.clone();
        this.act_on_pull(&target, Act::Merge(Some("REBASE")), directory, window, cx);
    });
    let said = question(cx);
    assert!(said.contains("Rebase and merge PR #7?"), "{said}");
    assert!(said.contains("--rebase"), "{said}");
    assert!(!asked(&root).contains("pr merge"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!asked(&root).contains("pr merge"));
    let _ = std::fs::remove_dir_all(&root);
}

/// Answers as `glab` would. It has a merge request once `made` is there.
const GLAB: &str = r#"
here=$(dirname "$0")
printf '%s\n' "$*" >> "$here/asked"
case "$*" in
  *"merge_requests?source_branch=topic&"*)
    [ -e "$here/made" ] || { echo '[]'; exit 0; }
    echo '[{"iid":6,"title":"Greet the world","state":"opened","source_branch":"topic","sha":"ab",
      "web_url":"https://gitlab.test/g/n/-/merge_requests/6"}]' ;;
  *merge_requests/6) echo '{"head_pipeline":{"id":11,"status":"success"}}' ;;
  *pipelines/11/jobs*) echo '[{"id":21,"name":"unit","stage":"test","status":"success"}]' ;;
  *jobs/21/trace) echo 'all good' ;;
  *jobs/21) echo '{"status":"success"}' ;;
  "api --hostname gitlab.test projects/g%2Fn") echo '{"default_branch":"main"}' ;;
  "mr create"*) : > "$here/made"; echo 'https://gitlab.test/g/n/-/merge_requests/6' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

#[gpui_kit::test]
fn a_merge_request_is_made_from_the_panel_and_its_pipeline_read(cx: &mut TestAppContext) {
    let root = scratch("gitlab");
    std::fs::write(root.join("glab"), GLAB).expect("script");
    let repository = root.join("repository");
    git(
        &repository,
        &["remote", "set-url", "origin", "git@gitlab.test:g/n.git"],
    );
    let bare = root.join("pushed.git").to_string_lossy().into_owned();
    git(
        &repository,
        &["remote", "set-url", "--push", "origin", &bare],
    );
    let (view, cx) = shown_at(cx, &repository);
    let script = root.join("glab").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.glab_program = vec!["sh".to_owned(), script];
            workbench.set_source_control(SourceControlConfig {
                open_after_create: true,
                ..SourceControlConfig::default()
            });
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    click("checks-new", cx);
    click("checks-create", cx);
    wait(cx, "made", |cx| cx.debug_bounds("checks-title").is_some());
    let said = asked(&root);
    assert!(said.contains("mr create --repo=https://gitlab.test/g/n --target-branch=main"));
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://gitlab.test/g/n/-/merge_requests/6")
    );
    click("check-1", cx);
    wait(cx, "the log", |cx| cx.debug_bounds("check-log").is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn the_settings_say_what_a_new_pull_request_starts_with(cx: &mut TestAppContext) {
    let root = scratch("defaults");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
            workbench.set_source_control(SourceControlConfig {
                draft: true,
                generate_on_open: true,
                open_after_create: true,
                ..SourceControlConfig::default()
            });
            // In the place of an agent: it reads the request and writes a title and a description.
            workbench.ai.drafts.command = [
                "sh",
                "-c",
                "cat >/dev/null; printf 'Say hi\\n\\nAll of it.'",
            ]
            .map(str::to_owned)
            .into();
        });
    });
    // The draft is of what is new since the branch left the main one.
    let repository = root.join("repository");
    git(&repository, &["branch", "-q", "main"]);
    std::fs::write(repository.join("greeting"), "hi\n").expect("write");
    git(&repository, &["add", "greeting"]);
    git(&repository, &["commit", "-q", "-m", "Greet the world"]);
    click("checks-new", cx);
    wait(cx, "the draft", |cx| {
        view.read_with(cx, |workbench, cx| {
            workbench
                .checks
                .form
                .as_ref()
                .is_some_and(|form| workbench.written(&form.body_field(), cx) == "All of it.")
        })
    });
    click("checks-create", cx);
    wait(cx, "made", |cx| cx.debug_bounds("checks-title").is_some());
    let said = asked(&root);
    assert!(said.contains("--base=main --head=topic --draft"), "{said}");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/o/n/pull/7")
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A checkout with an edit and a new file, in a window whose writer answers `says`.
fn dirty<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    let repository = root.join("repository");
    git(&repository, &["config", "user.name", "t"]);
    git(&repository, &["config", "user.email", "t@example.com"]);
    git(&repository, &["config", "commit.gpgsign", "false"]);
    std::fs::write(repository.join("greeting"), "hi\n").expect("write");
    let (view, cx) = shown_at(cx, &repository);
    let script = root.join("gh").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.ai.drafts.command = [
                "sh",
                "-c",
                "cat >/dev/null; printf 'Say hi\\n\\nAll of it.'",
            ]
            .map(str::to_owned)
            .into();
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    (view, cx)
}

fn said(repository: &Path, arguments: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(arguments)
        .current_dir(repository)
        .output()
        .expect("git");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

#[gpui_kit::test]
fn what_is_not_committed_is_committed_on_the_way_to_a_pull_request(cx: &mut TestAppContext) {
    let root = scratch("intent");
    let repository = root.join("repository");
    // The branch that the pull request is into.
    git(&repository, &["branch", "-q", "main"]);
    let (_, cx) = dirty(cx, &root);
    click("checks-new", cx);
    wait(cx, "made", |cx| cx.debug_bounds("checks-title").is_some());
    assert_eq!(said(&repository, &["status", "--porcelain"]), "");
    assert_eq!(said(&repository, &["log", "-1", "--format=%s"]), "Say hi");
    assert_eq!(
        said(&repository, &["show", "--name-only", "--format=", "HEAD"]),
        "greeting"
    );
    assert!(root.join("pushed.git/refs/heads/topic").exists());
    assert!(asked(&root).contains("pr create --repo=github.com/o/n --title=Say hi"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn nothing_is_committed_on_the_default_branch_for_a_pull_request(cx: &mut TestAppContext) {
    let root = scratch("intent-default");
    let repository = root.join("repository");
    git(&repository, &["branch", "-q", "-m", "main"]);
    let (view, cx) = dirty(cx, &root);
    click("checks-new", cx);
    wait(cx, "refused", |cx| {
        view.read_with(cx, |workbench, _| {
            workbench
                .review
                .said
                .as_ref()
                .is_some_and(|said| said.starts_with("Cannot create a pull request"))
        })
    });
    assert_eq!(said(&repository, &["status", "--porcelain"]), "?? greeting");
    assert_eq!(
        said(&repository, &["log", "-1", "--format=%s"]),
        "Greet the world"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn broken_checks_and_comments_are_handed_to_an_agent(cx: &mut TestAppContext) {
    let root = scratch("agents");
    std::fs::write(root.join("made"), "").expect("made");
    crate::stand_in::write(
        root.join("claude"),
        "#!/bin/sh\nfor last; do :; done\nprintf '%s\\n' \"$last\" >> \"$(dirname \"$0\")/told\"\nsleep 30\n",
    );
    let repository = root.join("repository");
    let (view, cx) = shown_at(cx, &repository);
    let program = vec!["sh".to_owned(), root.join("gh").display().to_string()];
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.gh_program = program;
            this.agent_path = Some(root.clone().into_os_string());
            this.session_roots = Some(orcxide_core::Roots::under(&root));
            this.toggle_side(Side::Checks, window, cx);
        });
    });
    let told = |root: &Path| std::fs::read_to_string(root.join("told")).unwrap_or_default();

    // With nothing saved, the checks go to the preferred agent at once.
    click("checks-fix", cx);
    wait(cx, "the agent", |_| {
        told(&root).contains("Broken check data:")
    });
    assert!(told(&root).contains("error: it broke"), "{}", told(&root));

    // The comments are shown in the dialog first, and their threads resolved once they are sent.
    click("comments-send-all", cx);
    assert!(!asked(&root).contains("resolveReviewThread"));
    click("pick-start", cx);
    wait(cx, "the thread resolved", |_| {
        asked(&root).contains("resolveReviewThread")
    });
    wait(cx, "the comments", |_| told(&root).contains("Say more."));
    let _ = std::fs::remove_dir_all(&root);
}

/// A pull request of the branch with `told` in the answer, and a repository that allows squashing and merging.
const STANDING: &str = r#"
here=$(dirname "$0")
printf '%s\n' "$*" >> "$here/asked"
case "$*" in
  "pr view"*) cat "$here/view.json" ;;
  *reviewThreads*) echo '{}' ;;
  *viewerDefaultMergeMethod*)
    echo '{"data":{"repository":{"viewerDefaultMergeMethod":"SQUASH","viewerPermission":"WRITE",
      "mergeCommitAllowed":true,"squashMergeAllowed":true,"autoMergeAllowed":true}}}' ;;
  *enablePullRequestAutoMerge*) echo '{}' ;;
  *) echo "unexpected: $*" >&2; exit 1 ;;
esac
"#;

/// The panel over a pull request that GitHub says `standing` of, with a branch that conflicts with its base.
fn standing<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
    standing: &str,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    let repository = root.join("repository");
    let commit = |text: &str| {
        std::fs::write(repository.join("greeting"), text).expect("write");
        git(&repository, &["add", "greeting"]);
        git(&repository, &["commit", "-q", "-m", text]);
    };
    commit("hello");
    git(&repository, &["checkout", "-q", "-b", "main"]);
    commit("good day");
    git(&repository, &["push", "-q", "origin", "main"]);
    git(&repository, &["checkout", "-q", "topic"]);
    commit("hi");
    let head = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repository)
        .output()
        .expect("git");
    let head = String::from_utf8_lossy(&head.stdout);
    let head = head.trim();
    std::fs::write(
        root.join("view.json"),
        format!(
            r#"{{"id":"PR_1","title":"Greet","state":"OPEN","isDraft":false,"url":"https://github.com/o/n/pull/7",
               "baseRefName":"main","baseRefOid":"{head}","headRefOid":"{head}",{standing}}}"#
        ),
    )
    .expect("view");
    std::fs::write(root.join("gh"), STANDING).expect("script");
    let (view, cx) = shown_at(cx, &repository);
    let program = vec!["sh".to_owned(), root.join("gh").display().to_string()];
    let root = root.to_path_buf();
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.gh_program = program;
            this.agent_path = Some(root.clone().into_os_string());
            this.session_roots = Some(orcxide_core::Roots::under(&root));
            this.toggle_side(Side::Checks, window, cx);
        });
    });
    (view, cx)
}

#[gpui_kit::test]
fn conflicts_are_named_and_keep_the_pull_request_from_being_merged(cx: &mut TestAppContext) {
    let root = scratch("conflicting");
    crate::stand_in::write(
        root.join("claude"),
        "#!/bin/sh\nfor last; do :; done\nprintf '%s\\n' \"$last\" >> \"$(dirname \"$0\")/told\"\nsleep 30\n",
    );
    let (view, cx) = standing(
        cx,
        &root,
        r#""mergeable":"CONFLICTING","mergeStateStatus":"DIRTY""#,
    );
    wait(cx, "the files", |cx| {
        cx.debug_bounds("checks-conflicts").is_some()
    });
    view.read_with(cx, |this, _| {
        let pull = this.shown_pull().expect("a pull request");
        let found = pull.conflicts.as_ref().expect("the conflicts");
        assert_eq!(found.files, ["greeting"]);
        assert_eq!(found.behind, 1);
    });
    // The button says why and does nothing.
    click("checks-merge", cx);
    view.read_with(cx, |this, _| assert!(this.confirmation.is_none()));
    assert!(!asked(&root).contains("pr merge"));

    click("checks-resolve-conflicts", cx);
    click("pick-start", cx);
    wait(cx, "the agent", |_| {
        std::fs::read_to_string(root.join("told"))
            .is_ok_and(|told| told.contains("- \"greeting\" (Conflict)"))
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn auto_merge_is_turned_on_once_it_is_agreed_to(cx: &mut TestAppContext) {
    let root = scratch("auto-merge");
    let (_, cx) = standing(
        cx,
        &root,
        r#""mergeable":"MERGEABLE","mergeStateStatus":"BLOCKED","reviewDecision":"REVIEW_REQUIRED""#,
    );
    click("checks-merge", cx);
    wait(cx, "the question", |cx| cx.debug_bounds("send").is_some());
    assert!(!asked(&root).contains("enablePullRequestAutoMerge"));
    click("send", cx);
    wait(cx, "turned on", |_| {
        let asked = asked(&root);
        asked.contains("enablePullRequestAutoMerge") && asked.contains("mergeMethod=SQUASH")
    });
    let _ = std::fs::remove_dir_all(&root);
}

/// Answers for a pull request on top of another one, and for a branch that can be stacked on one. Other questions go
/// to the script of `GH`.
const STACK: &str = r#"
here=$(dirname "$0")
case "$*" in
  *"stack { number"*)
    printf '%s\n' "$*" >> "$here/asked"
    echo '{"data":{"repository":{"pullRequest":{"stack":{"number":4,"size":2,"baseRefName":"main","entries":{"nodes":[
      {"position":1,"pullRequest":{"number":6,"title":"First","state":"OPEN","url":"https://github.com/o/n/pull/6"}},
      {"position":2,"pullRequest":{"number":7,"title":"Greet the world","state":"OPEN","url":"https://github.com/o/n/pull/7"}}
    ]}}}}}}'; exit 0 ;;
  *merge-async*) printf '%s\n' "$*" >> "$here/asked"; echo '{"status":"merged"}'; exit 0 ;;
  *"pulls?head=o%3Aone"*) printf '%s\n' "$*" >> "$here/asked"; echo '[{"number":5}]'; exit 0 ;;
  *"pulls?head=o%3Atopic&base=one"*) printf '%s\n' "$*" >> "$here/asked"; echo '[]'; exit 0 ;;
  *"stacks?pull_request="*) printf '%s\n' "$*" >> "$here/asked"; echo '[]'; exit 0 ;;
  *"repos/o/n/stacks "*) printf '%s\n' "$*" >> "$here/asked"; echo '{"number":9}'; exit 0 ;;
esac
. "$here/gh"
"#;

/// The panel of `root`, answered by `STACK`.
fn stacked<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    std::fs::write(root.join("stack"), STACK).expect("script");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let script = root.join("stack").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    (view, cx)
}

#[gpui_kit::test]
fn a_stack_is_shown_and_merged_through_once_agreed(cx: &mut TestAppContext) {
    let root = scratch("stack");
    std::fs::write(root.join("made"), "").expect("write");
    let (view, cx) = stacked(cx, &root);
    click("checks-stack", cx);
    wait(cx, "the map", |cx| {
        cx.debug_bounds("checks-stack-entry-6").is_some()
    });
    click("checks-merge", cx);
    wait(cx, "a question", |cx| {
        view.read_with(cx, |this, _| this.asked().is_some())
    });
    let said = view.read_with(cx, |this, _| this.asked().unwrap_or_default());
    assert!(said.contains("Merge through #7?"), "{said}");
    assert!(said.contains("Included: #6, #7."), "{said}");
    assert!(!asked(&root).contains("merge-async"));
    click("send", cx);
    wait(cx, "merged", |_| {
        asked(&root)
            .contains("repos/o/n/pulls/7/merge-async -f merge_action=direct_merge -f merge_method=")
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_new_pull_request_is_stacked_on_the_one_of_its_base(cx: &mut TestAppContext) {
    let root = scratch("stacking");
    let (view, cx) = stacked(cx, &root);
    click("checks-new", cx);
    wait(cx, "the form", |cx| {
        cx.debug_bounds("checks-create").is_some()
    });
    assert!(cx.debug_bounds("checks-stacked").is_none());
    cx.update(|window, cx| {
        let field = view.update(cx, |this, cx| {
            let form = this.checks.form.clone().expect("a form");
            this.line_field(form.base_field(), window, cx)
        });
        field.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    });
    cx.simulate_input("one");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(400));
    click("checks-stacked", cx);
    click("checks-create", cx);
    wait(cx, "registered", |_| {
        asked(&root)
            .contains("--method POST repos/o/n/stacks -F pull_requests[]=5 -F pull_requests[]=7")
    });
    assert!(asked(&root).contains("pr create --repo=github.com/o/n"));
    let _ = std::fs::remove_dir_all(&root);
}

/// Answers for a merge request that is there, and merges it. Other questions go to the script of `GLAB`.
const MERGING: &str = r#"
here=$(dirname "$0")
case "$*" in
  *merge_requests/6) printf '%s\n' "$*" >> "$here/asked"; cat "$here/standing"; exit 0 ;;
  "mr merge"*) printf '%s\n' "$*" >> "$here/asked"; exit 0 ;;
  *discussions/abc1*) printf '%s\n' "$*" >> "$here/asked"; cat >/dev/null; printf '{}'; exit 0 ;;
  */discussions?per_page=100) cat "$here/talk" 2>/dev/null || printf '[]'; exit 0 ;;
esac
. "$here/glab"
"#;

/// The panel of a merge request of which GitLab says `standing`.
fn merge_request<'a>(
    cx: &'a mut TestAppContext,
    root: &Path,
    standing: &str,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    std::fs::write(root.join("glab"), GLAB).expect("script");
    std::fs::write(root.join("merging"), MERGING).expect("script");
    std::fs::write(root.join("standing"), standing).expect("standing");
    std::fs::write(root.join("made"), "").expect("write");
    let repository = root.join("repository");
    git(
        &repository,
        &["remote", "set-url", "origin", "git@gitlab.test:g/n.git"],
    );
    let (view, cx) = shown_at(cx, &repository);
    let script = root.join("merging").to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.glab_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    (view, cx)
}

#[gpui_kit::test]
fn a_merge_request_is_merged_from_the_panel_once_agreed(cx: &mut TestAppContext) {
    let root = scratch("merge-request");
    let (_, cx) = merge_request(
        cx,
        &root,
        r#"{"sha":"abc123","detailed_merge_status":"mergeable"}"#,
    );
    click("checks-merge", cx);
    wait(cx, "a question", |cx| cx.debug_bounds("send").is_some());
    assert!(!asked(&root).contains("mr merge"));
    click("send", cx);
    wait(cx, "merged", |_| {
        asked(&root).contains("--yes --squash --sha=abc123")
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_merge_request_that_waits_for_approval_is_not_merged(cx: &mut TestAppContext) {
    let root = scratch("merge-request-blocked");
    let (view, cx) = merge_request(
        cx,
        &root,
        r#"{"sha":"abc123","detailed_merge_status":"not_approved"}"#,
    );
    click("checks-merge", cx);
    view.read_with(cx, |this, _| assert!(this.confirmation.is_none()));
    assert!(!asked(&root).contains("mr merge"));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_conversation_of_a_merge_request_is_read_and_resolved_in_the_panel(cx: &mut TestAppContext) {
    let root = scratch("merge-request-talk");
    std::fs::write(
        root.join("talk"),
        r#"[{"id":"abc1","notes":[{"system":false,"resolvable":true,"resolved":false,"body":"Why?",
            "author":{"username":"ann"},"position":{"new_path":"a.txt","new_line":1}}]}]"#,
    )
    .expect("talk");
    let (view, cx) = merge_request(
        cx,
        &root,
        r#"{"sha":"abc123","detailed_merge_status":"mergeable"}"#,
    );
    click("resolve-0", cx);
    wait(cx, "resolved", |_| {
        asked(&root).contains("discussions/abc1")
    });
    view.read_with(cx, |this, _| assert!(this.confirmation.is_none()));
    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn a_reaction_is_given_to_a_comment_of_a_thread(cx: &mut TestAppContext) {
    let root = scratch("thread-reactions");
    std::fs::write(root.join("made"), "").expect("write");
    let (view, cx) = shown_at(cx, &root.join("repository"));
    let gh = root.join("gh").to_string_lossy().into_owned();
    let script = root.join("gh-reactions").to_string_lossy().into_owned();
    let log = root.join("reacted").to_string_lossy().into_owned();
    let threads = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"id":"T1","isResolved":false,"path":"a","line":1,"comments":{"nodes":[{"id":"C_1","databaseId":1,"author":{"login":"ann"},"body":"x","reactionGroups":[{"content":"HEART","viewerHasReacted":false,"reactors":{"totalCount":1}}]}]}}]}}}}}"#;
    let answers = format!(
        "case \"$*\" in\n*addReaction*) echo \"$*\" >> '{log}'; echo '{{}}';;\n*reviewThreads*) cat <<'EOF'\n{threads}\nEOF\n;;\n*) exec sh '{gh}' \"$@\";;\nesac\n"
    );
    std::fs::write(&script, answers).expect("write");
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.gh_program = vec!["sh".to_owned(), script];
            workbench.toggle_side(Side::Checks, window, cx);
        });
    });
    wait(cx, "shown", |cx| {
        cx.debug_bounds("reaction-30000-0").is_some()
    });
    click("reaction-30000-0", cx);
    wait(cx, "reacted", |_| root.join("reacted").exists());
    let said = std::fs::read_to_string(root.join("reacted")).expect("the call");
    assert!(said.contains("subjectId=C_1"), "{said}");
    assert!(said.contains("content=HEART"), "{said}");
    let _ = std::fs::remove_dir_all(&root);
}
