use std::fs;
use std::path::PathBuf;

use super::*;

/// A repository with one commit on `main`, a remote with `topic` on it, in a directory of its own.
fn repository(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("orcxide-switch-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (work, remote) = (root.join("work"), root.join("remote.git"));
    fs::create_dir_all(&work).expect("directory");
    fs::create_dir_all(&remote).expect("directory");
    git::run(&remote, &["init", "-q", "--bare"]).expect("git");
    git::run(&work, &["init", "-q", "-b", "main"]).expect("git");
    for [name, value] in [
        ["user.name", "t"],
        ["user.email", "t@example.com"],
        ["core.hooksPath", "none"],
        ["commit.gpgsign", "false"],
    ] {
        git::run(&work, &["config", name, value]).expect("config");
    }
    git::run(
        &work,
        &["remote", "add", "origin", remote.to_str().expect("path")],
    )
    .expect("remote");
    fs::write(work.join("file"), "1\n").expect("write");
    git::run(&work, &["add", "file"]).expect("add");
    git::run(&work, &["commit", "-qm", "one"]).expect("commit");
    git::run(&work, &["push", "-q", "origin", "main:main", "main:topic"]).expect("push");
    git::run(&work, &["fetch", "-q"]).expect("fetch");
    (root, work)
}

fn current(work: &Path) -> String {
    git::run(work, &["branch", "--show-current"])
        .expect("branch")
        .trim()
        .to_owned()
}

#[test]
fn a_remote_branch_is_followed_and_a_new_one_is_made() {
    let (root, work) = repository("follow");
    let remote = remote_branches(&work, "TOP").expect("remote");
    assert_eq!(remote[0].name, "origin/topic");
    let rows = picker_rows(&local_branches(&work).expect("local"), &remote, "topic");
    // The current branch is always listed first.
    assert_eq!(rows[1].target, SwitchTarget::Remote("origin/topic".into()));
    assert!(rows[1].exact);
    // It is there to switch to, so it is not offered to be made.
    assert_eq!(rows.len(), 2);

    switch_guarded(&work, &rows[1].target).expect("switch");
    assert_eq!(current(&work), "topic");
    let upstream = git::run(&work, &["rev-parse", "--abbrev-ref", "topic@{u}"]);
    assert_eq!(upstream.expect("upstream").trim(), "origin/topic");

    switch_guarded(&work, &SwitchTarget::New("feature/one".into())).expect("new");
    assert_eq!(current(&work), "feature/one");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn changes_keep_a_checkout_from_being_switched_but_not_from_making_a_branch() {
    let (root, work) = repository("dirty");
    git::run(&work, &["branch", "other"]).expect("branch");
    fs::write(work.join("unknown"), "2\n").expect("write");
    assert_eq!(changed_count(&work).expect("count"), 1);
    let failure = switch_guarded(&work, &SwitchTarget::Local("other".into())).unwrap_err();
    assert_eq!(
        failure,
        SwitchFailure::Refused(
            "Commit or discard 1 changed file (unknown) before switching branches.".into(),
            None
        )
    );
    assert_eq!(current(&work), "main");
    switch_guarded(&work, &SwitchTarget::New("made".into())).expect("new");
    assert_eq!(current(&work), "made");
    assert!(work.join("unknown").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn commits_on_no_branch_are_not_left_behind() {
    let (root, work) = repository("detached");
    git::run(&work, &["switch", "-q", "--detach"]).expect("detach");
    fs::write(work.join("file"), "2\n").expect("write");
    git::run(&work, &["commit", "-qam", "two"]).expect("commit");
    let failure = switch_guarded(&work, &SwitchTarget::Local("main".into())).unwrap_err();
    assert!(
        matches!(&failure, SwitchFailure::Refused(said, _) if said.contains("detached commit")),
        "{failure:?}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_name_that_is_taken_offers_the_local_branch() {
    let (root, work) = repository("taken");
    git::run(&work, &["branch", "--no-track", "topic"]).expect("branch");
    let failure = switch_guarded(&work, &SwitchTarget::Remote("origin/topic".into())).unwrap_err();
    assert!(
        matches!(&failure, SwitchFailure::Refused(_, Some(existing)) if existing == "topic"),
        "{failure:?}"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_rows_put_the_current_branch_first_and_leave_out_what_a_worktree_holds() {
    let branch = |name: &str, committed_at, worktree: Option<&str>, current| LocalBranch {
        name: name.to_owned(),
        committed_at,
        worktree: worktree.map(PathBuf::from),
        current,
    };
    let local = [
        branch("old", 1, None, false),
        branch("main", 2, Some("/w"), true),
        branch("held", 9, Some("/other"), false),
        branch("new", 3, None, false),
    ];
    let names: Vec<_> = picker_rows(&local, &[], "")
        .iter()
        .map(|row| row.target.name().to_owned())
        .collect();
    assert_eq!(names, ["main", "new", "old"]);
    let rows = picker_rows(&local, &[], "ol");
    assert_eq!(
        rows.last().expect("row").target,
        SwitchTarget::New("ol".into())
    );
    // Another worktree holds it: it cannot be made either.
    assert!(picker_rows(&local, &[], "held").iter().all(|r| r.current));
    assert!(!valid_branch_name("a b"));
    assert!(!valid_branch_name("a/.b"));
    assert!(valid_branch_name("a/b"));
}
