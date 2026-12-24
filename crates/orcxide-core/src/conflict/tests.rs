use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::source::{source, stage_all};

struct Repository(PathBuf);

impl Repository {
    /// `main` and `other` change `both` in two ways; `other` changes `gone`, which `main` deletes, and adds `theirs`.
    fn parted(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-conflict-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let repository = Self(root);
        repository.git(&["init", "-q", "-b", "main"]);
        for [name, value] in [
            ["user.name", "t"],
            ["user.email", "t@example.com"],
            ["core.hooksPath", "none"],
            ["commit.gpgsign", "false"],
        ] {
            repository.git(&["config", name, value]);
        }
        repository.commit(&[("both", "base\n"), ("gone", "base\n"), ("kept", "base\n")]);
        repository.git(&["switch", "-q", "-c", "other"]);
        repository.commit(&[
            ("both", "theirs\n"),
            ("gone", "theirs\n"),
            ("theirs", "x\n"),
        ]);
        repository.git(&["switch", "-q", "main"]);
        repository.git(&["rm", "-q", "gone"]);
        repository.commit(&[("both", "ours\n")]);
        repository
    }

    fn git(&self, arguments: &[&str]) -> String {
        git::run(&self.0, arguments).expect("git")
    }

    /// A command that stops on conflicts.
    fn stops(&self, arguments: &[&str]) {
        assert!(git::run(&self.0, arguments).is_err(), "{arguments:?}");
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.0.join(name), content).expect("write");
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.0.join(name)).ok()
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (name, content) in files {
            self.write(name, content);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "change"]);
    }

    fn kinds(&self) -> Vec<(String, ConflictKind)> {
        let found = source(&self.0).expect("source").conflicts;
        found.into_iter().map(|c| (c.path, c.kind)).collect()
    }

    fn operation(&self) -> Option<Operation> {
        paused(&self.0).expect("paused").map(|p| p.operation)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_merge_is_solved_and_gone_on_with() {
    let repository = Repository::parted("solve");
    let directory = repository.path();
    repository.stops(&["merge", "other"]);
    assert_eq!(repository.operation(), Some(Operation::Merge));
    assert_eq!(
        repository.kinds(),
        [
            ("both".to_owned(), ConflictKind::BothModified),
            ("gone".to_owned(), ConflictKind::DeletedByUs),
        ]
    );
    // Staging everything leaves what is in conflict.
    repository.write("new", "n\n");
    stage_all(directory).expect("stage");
    assert_eq!(repository.kinds().len(), 2);
    assert!(
        source(directory)
            .expect("source")
            .staged
            .contains(&"new".to_owned())
    );
    assert!(proceed(directory, Operation::Merge).is_err());

    assert!(resolve(directory, "both", Resolution::KeepDeletion).is_err());
    repository.write("both", "both\n");
    resolve(directory, "both", Resolution::MarkResolved).expect("resolve");
    resolve(directory, "gone", Resolution::KeepDeletion).expect("resolve");
    assert_eq!(repository.read("gone"), None);
    assert!(resolve(directory, "gone", Resolution::KeepDeletion).is_err());
    proceed(directory, Operation::Merge).expect("go on");
    assert_eq!(repository.operation(), None);
    let message = repository.git(&["log", "-1", "--format=%B"]);
    assert!(message.starts_with("Merge branch 'other'"), "{message}");
    assert!(!message.contains('#'), "{message}");
}

#[test]
fn aborting_a_merge_names_what_is_lost_and_keeps_the_rest() {
    let repository = Repository::parted("merge");
    let directory = repository.path();
    // Not part of the merge: kept.
    repository.write("kept", "mine\n");
    repository.write("untracked", "mine\n");
    repository.stops(&["merge", "other"]);
    repository.write("both", "solved by hand\n");
    let plan = abort_plan(directory).expect("plan");
    assert_eq!(plan.files, ["both", "gone", "theirs"]);
    assert_eq!(plan.commits, [] as [String; 0]);

    // Something else is lost by now: nothing happens.
    repository.git(&["add", "kept"]);
    assert!(abort(&plan).is_err());
    assert_eq!(repository.read("both").as_deref(), Some("solved by hand\n"));
    repository.git(&["reset", "-q", "kept"]);

    abort(&plan).expect("abort");
    assert_eq!(repository.operation(), None);
    assert_eq!(repository.read("both").as_deref(), Some("ours\n"));
    assert_eq!(repository.read("gone"), None);
    assert_eq!(repository.read("theirs"), None);
    assert_eq!(repository.read("kept").as_deref(), Some("mine\n"));
    assert_eq!(repository.read("untracked").as_deref(), Some("mine\n"));
}

#[test]
fn a_rebase_names_its_commits_and_every_changed_file() {
    let repository = Repository::parted("rebase");
    let directory = repository.path();
    repository.git(&["switch", "-q", "other"]);
    // A first commit that applies, before the one that does not.
    repository.git(&["reset", "-q", "--hard", "main~1"]);
    repository.write("alone", "a\n");
    repository.git(&["add", "-A"]);
    repository.git(&["commit", "-qm", "alone"]);
    repository.commit(&[("both", "theirs\n")]);
    repository.stops(&["rebase", "main"]);
    let found = paused(directory).expect("paused").expect("paused");
    assert_eq!(found.operation, Operation::Rebase);
    assert_eq!(found.branch.as_deref(), Some("other"));
    repository.write("kept", "changed while stopped\n");
    let plan = abort_plan(directory).expect("plan");
    assert_eq!(plan.files, ["both", "kept"]);
    assert_eq!(plan.commits, ["alone"]);
    abort(&plan).expect("abort");
    assert_eq!(repository.read("kept").as_deref(), Some("base\n"));
    assert_eq!(repository.read("both").as_deref(), Some("theirs\n"));

    repository.stops(&["rebase", "main"]);
    repository.write("both", "both\n");
    resolve(directory, "both", Resolution::MarkResolved).expect("resolve");
    proceed(directory, Operation::Rebase).expect("go on");
    assert_eq!(repository.operation(), None);
}

#[test]
fn a_cherry_pick_and_a_revert_are_told_apart() {
    let repository = Repository::parted("pick");
    let directory = repository.path();
    repository.stops(&["cherry-pick", "other"]);
    assert_eq!(repository.operation(), Some(Operation::CherryPick));
    let plan = abort_plan(directory).expect("plan");
    assert_eq!(plan.files, ["both", "gone", "theirs"]);
    abort(&plan).expect("abort");
    assert_eq!(repository.operation(), None);

    repository.commit(&[("both", "later\n")]);
    repository.stops(&["revert", "HEAD~1"]);
    assert_eq!(repository.operation(), Some(Operation::Revert));
    let plan = abort_plan(directory).expect("plan");
    abort(&plan).expect("abort");
    assert_eq!(repository.operation(), None);
}
