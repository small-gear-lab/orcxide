use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::source::{commit, stage_all};

fn run(directory: &Path, arguments: &[&str]) -> String {
    git::run(directory, arguments).expect("git")
}

fn identity(directory: &Path) {
    for [name, value] in [
        ["user.name", "t"],
        ["user.email", "t@example.com"],
        ["core.hooksPath", "none"],
        ["commit.gpgsign", "false"],
        // Whatever the settings of the machine say.
        ["pull.ff", "true"],
        ["pull.rebase", "false"],
    ] {
        run(directory, &["config", name, value]);
    }
}

fn written(directory: &Path, file: &str, message: &str) {
    fs::write(directory.join(file), message).expect("write");
    stage_all(directory).expect("stage");
    commit(directory, message, false).expect("commit");
}

/// A remote with a `main`, and two clones of it.
fn two_clones(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("seed")).expect("directory");
    let seed = root.join("seed");
    run(&seed, &["init", "-q", "-b", "main"]);
    identity(&seed);
    written(&seed, "a", "first");
    run(&root, &["clone", "-q", "--bare", "seed", "remote.git"]);
    let clone = |name: &str| {
        run(&root, &["clone", "-q", "remote.git", name]);
        identity(&root.join(name));
        root.join(name)
    };
    let (mine, theirs) = (clone("mine"), clone("theirs"));
    (root, mine, theirs)
}

fn apart(directory: &Path) -> Option<(u32, u32)> {
    source(directory).expect("source").apart
}

#[test]
fn a_branch_that_has_parted_is_synced_with_a_merge() {
    let (root, mine, theirs) = two_clones("sync");
    written(&theirs, "theirs", "theirs");
    push(&theirs).expect("push");
    written(&mine, "mine", "mine");
    assert_eq!(pull_plan(&mine).expect("plan"), Pulling::Freely);
    sync(&mine).expect("sync");
    assert_eq!(apart(&mine), Some((0, 0)));
    assert!(mine.join("theirs").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_pull_that_rebases_says_what_it_rewrites() {
    let (root, mine, theirs) = two_clones("pullrebase");
    written(&theirs, "theirs", "theirs");
    push(&theirs).expect("push");
    written(&mine, "mine", "mine");
    run(&mine, &["config", "pull.rebase", "true"]);
    let Pulling::Rewriting(rewritten) = pull_plan(&mine).expect("plan") else {
        panic!("not a rewrite");
    };
    assert_eq!(rewritten.len(), 1);
    assert!(rewritten[0].ends_with("mine (t)"), "{rewritten:?}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn where_only_a_fast_forward_is_allowed_a_parted_branch_is_not_merged() {
    let (root, mine, theirs) = two_clones("ffonly");
    written(&theirs, "theirs", "theirs");
    push(&theirs).expect("push");
    written(&mine, "mine", "mine");
    run(&mine, &["config", "pull.ff", "only"]);
    assert_eq!(pull_plan(&mine).expect("plan"), Pulling::Freely);
    let head = apart(&mine);
    // Git says why, and nothing is merged or pushed.
    let failed = sync(&mine).expect_err("parted").to_string();
    assert!(failed.contains("fast-forward"), "{failed}");
    assert_eq!(apart(&mine), head);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_forced_push_names_what_is_lost_and_keeps_what_it_has_not_seen() {
    let (root, mine, theirs) = two_clones("force");
    written(&theirs, "theirs", "theirs");
    push(&theirs).expect("push");
    written(&mine, "mine", "mine");
    let plan = overwrite_plan(&mine).expect("plan");
    assert_eq!(plan.upstream, "origin/main");
    assert_eq!(plan.lost.len(), 1);
    assert!(plan.lost[0].ends_with("theirs (t)"), "{:?}", plan.lost);

    // More arrives after the question was asked: it is not overwritten.
    written(&theirs, "late", "late");
    push(&theirs).expect("push");
    assert!(force_push(&mine, &plan).is_err());
    run(&mine, &["fetch", "-q"]);
    assert!(force_push(&mine, &plan).is_err());

    let plan = overwrite_plan(&mine).expect("plan");
    assert_eq!(plan.lost.len(), 2);
    force_push(&mine, &plan).expect("push");
    assert_eq!(apart(&mine), Some((0, 0)));
    assert!(!run(&mine, &["log", "--format=%s", "origin/main"]).contains("late"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_rebase_from_the_base_names_the_commits_it_rewrites() {
    let (root, mine, theirs) = two_clones("rebase");
    run(&mine, &["switch", "-q", "-c", "topic"]);
    written(&mine, "one", "one");
    push(&mine).expect("push");
    written(&mine, "two", "two");
    assert_eq!(rebase_base(&mine).as_deref(), Some("origin/main"));
    let error = rebase_plan(&mine).expect_err("nothing new");
    assert!(error.to_string().contains("nothing new"), "{error}");
    written(&theirs, "theirs", "theirs");
    push(&theirs).expect("push");

    fs::write(mine.join("one"), "typed").expect("write");
    let error = rebase_plan(&mine).expect_err("changes");
    assert!(error.to_string().contains("commit or stash"), "{error}");
    run(&mine, &["checkout", "-q", "one"]);

    let plan = rebase_plan(&mine).expect("plan");
    assert_eq!((plan.rewritten.len(), plan.pushed), (2, 1));
    let (last, pushed) = amend_plan(&mine).expect("plan");
    assert!(last.ends_with("two (t)") && !pushed, "{last}");
    written(&mine, "three", "three");
    assert!(rebase(&mine, &plan).is_err());
    let plan = rebase_plan(&mine).expect("plan");
    rebase(&mine, &plan).expect("rebase");
    assert!(mine.join("theirs").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_fast_forward_moves_on_only_a_branch_with_no_commit_of_its_own() {
    let (root, mine, theirs) = two_clones("fastforward");
    written(&theirs, "theirs", "theirs");
    run(&theirs, &["push", "-q"]);
    super::fast_forward(&mine).expect("moved on");
    assert!(mine.join("theirs").is_file());
    written(&mine, "mine", "mine");
    written(&theirs, "more", "more");
    run(&theirs, &["push", "-q"]);
    assert!(super::fast_forward(&mine).is_err());
    assert!(!mine.join("more").exists());
    let _ = std::fs::remove_dir_all(root);
}
