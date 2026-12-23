//! Against real repositories made for each test.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{NewWorktree, Registry, Removal, Removed, base_ref, create, list, remove};

struct Scratch(PathBuf);

impl Scratch {
    /// A directory with a repository `repo` that has one commit on `main`.
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-core-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).expect("directory");
        // As git names it, without links in between.
        let scratch = Self(root.canonicalize().expect("canonical"));
        git(&scratch.repository(), &["init", "-q", "-b", "main"]);
        git(&scratch.repository(), &["config", "user.name", "Test"]);
        git(
            &scratch.repository(),
            &["config", "user.email", "test@example.invalid"],
        );
        git(
            &scratch.repository(),
            &["config", "commit.gpgsign", "false"],
        );
        commit(&scratch.repository(), "first");
        scratch
    }

    fn repository(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn root(&self) -> PathBuf {
        self.0.join("workspaces")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .expect("git");
    assert!(status.success(), "git {arguments:?}");
}

fn commit(directory: &Path, file: &str) {
    fs::write(directory.join(file), file).expect("write");
    git(directory, &["add", file]);
    git(directory, &["commit", "-q", "-m", file, "--no-verify"]);
}

fn named(name: &str) -> NewWorktree {
    NewWorktree {
        name: name.to_owned(),
        ..NewWorktree::default()
    }
}

#[test]
fn a_worktree_is_made_listed_and_removed_with_its_branch() {
    let scratch = Scratch::new("make");
    let repository = scratch.repository();
    assert_eq!(base_ref(&repository).expect("base"), "main");

    let made = create(&repository, &named("Fix login"), &scratch.root()).expect("create");
    assert_eq!(made.path, scratch.root().join("repo/Fix-login"));
    assert_eq!(made.branch.as_deref(), Some("Fix-login"));
    assert!(made.path.join("first").exists());
    assert_eq!(list(&repository).expect("list").len(), 2);
    assert!(create(&repository, &named("Fix login"), &scratch.root()).is_err());

    let how = Removal {
        force: false,
        delete_branch: true,
    };
    assert_eq!(
        remove(&repository, &made.path, how).expect("remove"),
        Removed::AndBranch
    );
    assert!(!made.path.exists());
}

#[test]
fn work_that_is_not_committed_or_merged_is_not_thrown_away() {
    let scratch = Scratch::new("keep");
    let repository = scratch.repository();
    let made = create(&repository, &named("work"), &scratch.root()).expect("create");
    fs::write(made.path.join("draft"), "draft").expect("write");

    let how = Removal {
        force: false,
        delete_branch: true,
    };
    assert!(remove(&repository, &made.path, how).is_err());
    assert!(made.path.join("draft").exists());

    commit(&made.path, "draft");
    assert_eq!(
        remove(&repository, &made.path, how).expect("remove"),
        Removed::BranchKept(Some("work".to_owned()))
    );
    // The branch is checked out again, with its commit.
    let again = create(&repository, &named("work"), &scratch.root()).expect("create");
    assert!(again.path.join("draft").exists());
    assert!(remove(&repository, &repository, how).is_err());
}

#[test]
fn a_repository_is_added_once_from_any_of_its_worktrees() {
    let scratch = Scratch::new("add");
    let repository = scratch.repository();
    let made = create(&repository, &named("side"), &scratch.root()).expect("create");
    let file = scratch.0.join("state/registry.json");

    let mut registry = Registry::load(file.clone()).expect("load");
    let added = registry.add(&made.path).expect("add");
    assert_eq!(added.path, repository);
    assert_eq!(added.name, "repo");
    registry.add(&repository).expect("add again");
    assert_eq!(registry.repositories().len(), 1);
    assert!(registry.add(&scratch.0).is_err());

    let mut registry = Registry::load(file.clone()).expect("load again");
    assert_eq!(registry.repositories(), [added]);
    registry.forget(&repository).expect("forget");
    assert_eq!(
        Registry::load(file.clone()).expect("load").repositories(),
        []
    );
    assert!(repository.exists());

    fs::write(&file, "not json").expect("write");
    assert!(Registry::load(file).is_err());
}
