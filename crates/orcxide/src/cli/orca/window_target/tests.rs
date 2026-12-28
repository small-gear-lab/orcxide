use std::process::Command;
use std::sync::Arc;

use orcxide_core::{Places, Projects};

use super::*;
use crate::cli::orca::test_call;

fn git(directory: &Path, words: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(words)
        .env_remove("GIT_DIR")
        .output()
        .expect("git");
    assert!(done.status.success(), "{words:?}");
}

#[test]
fn a_name_is_a_project_or_a_workspace_and_both_is_refused() {
    let root = std::env::temp_dir().join(format!("orcxide-cli-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repository = root.join("web");
    std::fs::create_dir_all(&repository).expect("directory");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let side = root.join("side");
    let side_text = side.to_string_lossy().into_owned();
    git(
        &repository,
        &["worktree", "add", "-q", "-b", "fix-login", &side_text],
    );
    // A branch named like the project.
    let twin = root.join("twin").to_string_lossy().into_owned();
    git(&repository, &["worktree", "add", "-q", "-b", "web2", &twin]);
    let other = root.join("web2");
    std::fs::create_dir_all(&other).expect("directory");
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["commit", "-q", "--allow-empty", "-m", "start"]);
    let root = root.canonicalize().expect("path");
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Arc::new(Projects::open(places).expect("projects"));
    let web = projects.add(&root.join("web")).expect("add").path;
    projects.add(&root.join("web2")).expect("add");
    let repositories = Repositories::Local(Some(projects));
    let named = |words: &[&str]| {
        of(&test_call("open", &root, words), &repositories)
            .map(|t| (t.claim, t.label))
            .map_err(|failure| failure.message)
    };

    assert_eq!(
        named(&["--new-window", "web"]),
        Ok((Claim::Project(web), "web".to_owned()))
    );
    assert_eq!(
        named(&["--new-window", "branch:fix-login"]).map(|(claim, _)| claim),
        Ok(Claim::Workspace(root.join("side")))
    );
    assert_eq!(
        named(&["--new-window", "fix-login"]).map(|(claim, _)| claim),
        Ok(Claim::Workspace(root.join("side")))
    );
    let both = named(&["--new-window", "web2"]).expect_err("two things");
    assert!(both.contains("both a project and a workspace"), "{both}");
    assert_eq!(
        named(&["--new-window", "--project", "web2"]).map(|(claim, _)| claim),
        Ok(Claim::Project(root.join("web2")))
    );
    for (words, says) in [
        (&["--new-window"][..], "Pass a project"),
        (&["--new-window", "gone"], "No project or workspace"),
        (&["--new-window", "web", "--project", "web"], "not both"),
        (
            &["--new-window", "--project", "web", "--bot", "b"],
            "only one",
        ),
        (&["--new-window", "web", "--host", "box"], "SSH hosts"),
    ] {
        let said = named(words).expect_err(says);
        assert!(said.contains(says), "{said}");
    }
}
