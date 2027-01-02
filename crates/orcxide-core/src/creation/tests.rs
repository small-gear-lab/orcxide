use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use super::*;
use crate::worktree::{self, NewWorktree};

use crate::stand_in_program;

struct Made(PathBuf);

impl Made {
    /// A repository whose checkout waits in its hook until it is ended.
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-cancel-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).expect("created");
        let made = Self(fs::canonicalize(root).expect("there"));
        for arguments in [
            &["init", "--quiet", "--initial-branch=main"][..],
            &["config", "user.name", "t"],
            &["config", "user.email", "t@example.invalid"],
            &["config", "core.hooksPath", ".git/hooks"],
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        ] {
            made.git(arguments);
        }
        made
    }

    fn repository(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn git(&self, arguments: &[&str]) -> String {
        git::run(&self.repository(), arguments).expect("git")
    }

    /// The hook says that it runs, and then does not end.
    fn waits(&self) {
        let running = self.0.join("running");
        stand_in_program::write(
            self.repository().join(".git/hooks/post-checkout"),
            &format!("#!/bin/sh\n: > '{}'\nsleep 60\n", running.display()),
        );
    }

    fn cancel_in_the_hook(&self, make: impl FnOnce(&Job) -> Result<(), Error> + Send) -> Job {
        let job = Job::new(Some(self.0.join("report")));
        let since = Instant::now();
        thread::scope(|scope| {
            let making = scope.spawn(|| make(&job));
            while !self.0.join("running").exists() {
                assert!(
                    since.elapsed() < Duration::from_secs(30),
                    "the hook did not run"
                );
                thread::sleep(Duration::from_millis(10));
            }
            // As another process sees it: by the files alone.
            let other = Job::new(Some(self.0.join("report")));
            assert_eq!(other.step().phase, Phase::Creating);
            other.cancel();
            let said = making.join().expect("ended").expect_err("cancelled");
            assert_eq!(said.to_string(), "the creation was cancelled");
        });
        assert!(
            since.elapsed() < Duration::from_secs(40),
            "the hook was waited for"
        );
        job.forget();
        assert!(!self.0.join("report").exists());
        job
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create(job: &Job, repository: &Path, wanted: &NewWorktree, root: &Path) -> Result<(), Error> {
    worktree::create_in_with(&Watched(job), repository, wanted, root, &[]).map(drop)
}

#[test]
fn a_cancelled_creation_ends_git_and_takes_back_its_directory_and_branch() {
    let made = Made::new("new");
    made.waits();
    let root = made.0.join("workspaces");
    let wanted = NewWorktree {
        name: "work".to_owned(),
        ..NewWorktree::default()
    };
    made.cancel_in_the_hook(|job| create(job, &made.repository(), &wanted, &root));
    assert!(!root.join("work").exists());
    assert_eq!(worktree::list(&made.repository()).expect("listed").len(), 1);
    assert_eq!(
        made.git(&["branch", "--format=%(refname:short)"]).trim(),
        "main"
    );
    // The name is free again.
    fs::remove_file(made.repository().join(".git/hooks/post-checkout")).expect("removed");
    create(&Job::default(), &made.repository(), &wanted, &root).expect("made");
}

#[test]
fn a_cancelled_creation_keeps_the_branch_and_the_directory_that_were_there() {
    let made = Made::new("kept");
    made.git(&["branch", "mine"]);
    made.waits();
    let root = made.0.join("workspaces");
    fs::create_dir_all(root.join("work")).expect("created");
    let wanted = NewWorktree {
        name: "work".to_owned(),
        branch: Some("mine".to_owned()),
        ..NewWorktree::default()
    };
    // A directory that is there refuses `create_in`; `create_beside` lets `git` use an empty one.
    made.cancel_in_the_hook(|job| {
        let beside = made.0.join("repo-work");
        fs::create_dir_all(&beside).expect("created");
        let git = Watched(job);
        worktree::create_beside(&git, &made.repository(), &wanted).map(drop)
    });
    assert!(
        made.0
            .join("repo-work")
            .read_dir()
            .expect("stays")
            .next()
            .is_none()
    );
    assert_eq!(worktree::list(&made.repository()).expect("listed").len(), 1);
    made.git(&["show-ref", "--verify", "refs/heads/mine"]);
}

#[test]
fn a_branch_that_got_commits_of_its_own_stays() {
    let made = Made::new("moved");
    let path = made.0.join("work");
    let before = Before::see(&made.repository(), &path, "work", Some("main"));
    made.git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        "work",
        path.to_str().expect("path"),
    ]);
    git::run(&path, &["commit", "--quiet", "--allow-empty", "-m", "more"]).expect("committed");
    before.take_back();
    assert!(!path.exists());
    made.git(&["show-ref", "--verify", "refs/heads/work"]);
}

#[test]
fn nothing_that_was_there_is_taken_back() {
    let made = Made::new("taken");
    let path = made.0.join("work");
    fs::create_dir_all(&path).expect("created");
    fs::write(path.join("notes"), "mine").expect("written");
    Before::see(&made.repository(), &path, "work", Some("main")).take_back();
    assert_eq!(
        fs::read_to_string(path.join("notes")).expect("kept"),
        "mine"
    );
}

#[test]
fn the_percent_of_a_meter_is_read_in_any_language() {
    assert_eq!(percent_of("Updating files:  45% (9/20)"), Some(45));
    assert_eq!(
        percent_of("ファイルを更新しています: 100% (3/3), 完了."),
        Some(100)
    );
    assert_eq!(percent_of("fatal: 45% of nothing"), None);
    assert_eq!(
        without_meters(b"Preparing\nUpdating files:  45% (9/20)\rfatal: no\n"),
        "Preparing\nfatal: no"
    );
}
