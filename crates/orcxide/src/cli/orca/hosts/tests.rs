use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use orcxide_core::{Places, Projects};

use super::super::test_call;
use super::*;

fn git(directory: &Path, words: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(words)
        .output()
        .expect("git");
    assert!(done.status.success(), "{words:?}");
}

#[test]
fn a_clone_on_a_host_is_a_setup_of_its_project_and_takes_a_new_worktree() {
    let root = std::env::temp_dir().join(format!("orcxide-cli-hosts-{}", std::process::id()));
    let (here, there, alone) = (
        root.join("app"),
        root.join("host/app"),
        root.join("host/tool"),
    );
    for (repository, origin) in [
        (&here, "git@example.invalid:acme/app.git"),
        (&there, "https://example.invalid/acme/app"),
        (&alone, "git@example.invalid:acme/tool.git"),
    ] {
        std::fs::create_dir_all(repository).expect("directory");
        git(repository, &["init", "-q"]);
        git(
            repository,
            &["commit", "-q", "--allow-empty", "-m", "start"],
        );
        git(repository, &["remote", "add", "origin", origin]);
    }
    std::fs::write(there.join("orca.yaml"), "scripts:\n  setup: touch ran\n").expect("written");
    git(&there, &["add", "orca.yaml"]);
    git(&there, &["commit", "-q", "-m", "setup"]);
    // What `ssh` is given last is run here, as the shell of the host would.
    let ssh = root.join("ssh");
    crate::stand_in::write(
        &ssh,
        "#!/bin/sh\nfor last; do :; done\nexec sh -c \"$last\"\n",
    );
    let projects = Arc::new(
        Projects::open(Places {
            registry: root.join("registry.json"),
            worktrees: root.join("worktrees"),
        })
        .expect("projects"),
    );
    projects.add(&here).expect("add");
    let repositories = Repositories::Local(Some(projects));
    let remote = |repository: &Path| Remote {
        host: "box".to_owned(),
        repository: repository.to_owned(),
        forward: Vec::new(),
    };
    let hosts = Hosts {
        ssh,
        targets: Vec::new(),
        remotes: vec![remote(&there), remote(&alone), remote(&root.join("gone"))],
        wanted: crate::config::WorkspacesConfig::default(),
    };

    let setups = hosts.setups(&repositories, None, None);
    let project = super::super::repo::id(&repositories.list()[0].repository.path);
    assert_eq!(setups[0]["projectId"], project.as_str());
    assert_eq!(setups[0]["hostId"], "ssh:box");
    assert_eq!(setups[1]["projectId"], setups[1]["id"]);
    assert_eq!(setups[2]["setupState"], "error");
    assert_eq!(
        hosts.setups(&repositories, Some("box"), Some("app")).len(),
        1
    );
    assert_eq!(
        hosts.setups(&repositories, Some("other"), None),
        Vec::<Value>::new()
    );

    let create = |words: &[&str]| {
        let call = test_call("worktree create", &root, words);
        hosts.create(&repositories, &call, "box")
    };
    let refused = create(&["--project", "app", "--name", "x", "--agent", "codex"]);
    assert_eq!(
        refused
            .map(|reply| reply.text)
            .expect_err("refused")
            .message,
        "--agent is not available for a workspace on an SSH host."
    );
    let made = create(&["--project", "app", "--name", "fix"]).expect("made");
    let path = made.result["worktree"]["path"].as_str().expect("a path");
    assert!(Path::new(path).join(".git").exists(), "{path}");
    assert!(
        made.text.contains("The setup script was not run"),
        "{}",
        made.text
    );
    assert!(!Path::new(path).join("ran").exists());
    // A project that is on the host alone is named as its folder there.
    let made = create(&["--project", "tool", "--name", "fix", "--setup", "skip"]).expect("made");
    assert!(!made.text.contains("warning"), "{}", made.text);
    let missing = create(&["--project", "nothing", "--name", "fix"]);
    assert!(missing.map(|reply| reply.text).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_host_is_named_with_or_without_ssh_before_it() {
    assert_eq!(host("local"), Ok(Host::Local));
    assert_eq!(host("ssh:box"), Ok(Host::Ssh("box".to_owned())));
    assert_eq!(host("box"), Ok(Host::Ssh("box".to_owned())));
    assert!(host("runtime:x").is_err());
    assert!(host("ssh:").is_err());
}
