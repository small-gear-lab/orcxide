use super::*;

struct Repository(PathBuf);

impl Repository {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-rewind-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let repository = Self(root.canonicalize().expect("canonicalize"));
        repository.git(&["init", "--quiet"]);
        repository
    }

    fn git(&self, arguments: &[&str]) -> String {
        line(&git(&self.0, None, arguments, &[], RESTORE_MOST).expect("git"))
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, text).expect("write");
    }

    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.0.join(path)).ok()
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn files_go_back_to_the_snapshot_and_what_was_there_is_kept() {
    let repository = Repository::new("back");
    repository.write(".gitignore", "ignored\n");
    repository.write("changed", "before\n");
    repository.write("removed", "kept\n");
    repository.write("staged", "staged\n");
    repository.git(&["add", "staged"]);
    let staged = repository.git(&["diff", "--cached", "--name-only"]);
    capture(&repository.0, "do it", 1_000_000).expect("capture");
    repository.write("changed", "after\n");
    fs::remove_file(repository.0.join("removed")).expect("remove");
    repository.write("new/deep/file", "new\n");
    repository.write("ignored", "left alone\n");

    let preview = preview(&repository.0, "do it\n", 1001).expect("preview");
    let mut said: Vec<_> = preview
        .changes
        .iter()
        .map(|c| (c.path.as_str(), c.kind))
        .collect();
    said.sort_by_key(|(path, _)| *path);
    assert_eq!(
        said,
        [
            ("changed", Kind::Replace),
            ("new/deep/file", Kind::Delete),
            ("removed", Kind::Create),
        ]
    );
    // Looking changes nothing.
    assert_eq!(repository.read("changed").as_deref(), Some("after\n"));

    let Ok(Restored::Done(backup)) = restore(&preview, 2_000_000) else {
        panic!("not restored");
    };
    assert_eq!(repository.read("changed").as_deref(), Some("before\n"));
    assert_eq!(repository.read("removed").as_deref(), Some("kept\n"));
    assert!(!repository.0.join("new").exists());
    assert_eq!(repository.read("ignored").as_deref(), Some("left alone\n"));
    assert_eq!(repository.git(&["diff", "--cached", "--name-only"]), staged);
    let kept = repository.git(&["show", &format!("{backup}:new/deep/file")]);
    assert_eq!(kept, "new");
}

#[test]
fn a_restore_refuses_what_was_not_said() {
    let repository = Repository::new("unsaid");
    repository.write("a", "1\n");
    capture(&repository.0, "go", 1_000_000).expect("capture");
    repository.write("a", "2\n");
    let preview = preview(&repository.0, "go", 1000).expect("preview");
    repository.write("b", "written meanwhile\n");
    assert!(matches!(
        restore(&preview, 2_000_000),
        Err(Refusal::Failed(_))
    ));
    assert_eq!(repository.read("a").as_deref(), Some("2\n"));
    assert_eq!(repository.read("b").as_deref(), Some("written meanwhile\n"));
    fs::remove_file(repository.0.join("b")).expect("remove");
    fs::write(repository.0.join(".git/index.lock"), "").expect("lock");
    assert_eq!(restore(&preview, 2_000_000), Err(Refusal::IndexLocked));
}

#[test]
fn only_the_snapshot_of_the_message_is_taken() {
    let repository = Repository::new("which");
    repository.write("a", "1\n");
    capture(&repository.0, "first", 1_000_000).expect("capture");
    assert_eq!(
        preview(&repository.0, "other", 1000),
        Err(Refusal::NoSnapshot)
    );
    // Recorded before the snapshot was taken, or long after it.
    assert_eq!(
        preview(&repository.0, "first", 900),
        Err(Refusal::NoSnapshot)
    );
    assert_eq!(
        preview(&repository.0, "first", 5000),
        Err(Refusal::NoSnapshot)
    );
    let outside = std::env::temp_dir();
    assert_eq!(capture(&outside, "first", 1), Err(Refusal::NotGit));
}
