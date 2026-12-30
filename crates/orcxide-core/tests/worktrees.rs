//! Against real repositories made for each test.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{
    BranchPrefix, BranchRefusal, Changes, CommandSource, Loss, NewWorktree, Places, Projects,
    Registry, Removal, Removed, RepositorySettings, base_ref, branches, clone_repository,
    commits_only_in, create, create_repository, force_delete_branch, kept_branch, list, loss,
    remove,
};
use std::sync::atomic::AtomicBool;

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
        skip_archive: false,
        archive_must_succeed: false,
        changes: Changes::Keep,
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
        skip_archive: false,
        archive_must_succeed: false,
        changes: Changes::Keep,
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
fn a_kept_branch_says_what_it_alone_holds_and_goes_only_where_it_was() {
    let scratch = Scratch::new("kept");
    let repository = scratch.repository();
    let made = create(&repository, &named("work"), &scratch.root()).expect("create");
    commit(&made.path, "one");
    // It is in use: it was not kept by a removal.
    assert_eq!(kept_branch(&repository, "work"), None);
    let how = Removal {
        delete_branch: true,
        ..Removal::default()
    };
    remove(&repository, &made.path, how).expect("remove");
    let head = kept_branch(&repository, "work").expect("kept");
    let lost = commits_only_in(&repository, "work").expect("log");
    assert_eq!(lost.len(), 1);
    assert!(lost[0].ends_with(" one"), "{lost:?}");

    // It moved since: nothing is deleted.
    git(&repository, &["update-ref", "refs/heads/work", "main"]);
    assert_eq!(
        force_delete_branch(&repository, "work", &head),
        Err(BranchRefusal::Moved)
    );
    git(&repository, &["update-ref", "refs/heads/work", &head]);
    // A worktree has it again.
    let again = create(&repository, &named("work"), &scratch.root()).expect("create");
    assert_eq!(
        force_delete_branch(&repository, "work", &head),
        Err(BranchRefusal::CheckedOut)
    );
    remove(&repository, &again.path, Removal::default()).expect("remove");
    assert_eq!(force_delete_branch(&repository, "work", &head), Ok(()));
    assert_eq!(kept_branch(&repository, "work"), None);
}

#[test]
fn a_default_branch_stays_when_its_workspace_goes_and_cannot_be_forced() {
    let scratch = Scratch::new("default-branch");
    let repository = scratch.repository();
    let how = Removal {
        delete_branch: true,
        ..Removal::default()
    };
    let remote_head = "refs/remotes/origin/HEAD";
    git(&repository, &["remote", "add", "origin", "."]);
    git(
        &repository,
        &["update-ref", "refs/remotes/origin/develop", "main"],
    );
    let cases: [(&str, &[&str]); 3] = [
        ("master", &[]),
        ("trunk", &["config", "init.defaultBranch", "trunk"]),
        (
            "develop",
            &["symbolic-ref", remote_head, "refs/remotes/origin/develop"],
        ),
    ];
    for (branch, setup) in cases {
        if !setup.is_empty() {
            git(&repository, setup);
        }
        let made = create(&repository, &named(branch), &scratch.root()).expect("create");
        // It holds nothing of its own, so only its being a default keeps it.
        remove(&repository, &made.path, how).expect("remove");
        let head = kept_branch(&repository, branch).expect(branch);
        assert_eq!(
            force_delete_branch(&repository, branch, &head),
            Err(BranchRefusal::Protected)
        );
        assert_eq!(kept_branch(&repository, branch), Some(head));
    }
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
    assert!(registry.add(&repository.join("first")).is_err());
    assert!(registry.add(&scratch.0.join("nowhere")).is_err());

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

#[test]
fn a_new_worktree_gets_what_the_repository_asks_for() {
    let scratch = Scratch::new("carry");
    let repository = scratch.repository();
    fs::write(repository.join(".gitignore"), "/.env\n/cache/\n/local/\n").expect("write");
    fs::write(
        repository.join("orca.yaml"),
        "worktree:\n  sharedDirectories: [cache, src]\n",
    )
    .expect("write");
    fs::write(
        repository.join(".worktreeinclude"),
        "# local\n.env\nlocal\nfirst\n../outside\n",
    )
    .expect("write");
    git(
        &repository,
        &["add", ".gitignore", "orca.yaml", ".worktreeinclude"],
    );
    git(
        &repository,
        &["commit", "-q", "-m", "config", "--no-verify"],
    );
    fs::write(repository.join(".env"), "secret").expect("write");
    for directory in ["cache", "local/deep"] {
        fs::create_dir_all(repository.join(directory)).expect("directory");
    }
    fs::write(repository.join("local/deep/file"), "x").expect("write");

    let made = create(&repository, &named("carry"), &scratch.root()).expect("create");
    assert_eq!(
        fs::read_to_string(made.path.join(".env")).expect("copy"),
        "secret"
    );
    assert!(made.path.join("local/deep/file").is_file());
    assert!(!made.path.join("local").is_symlink());
    assert!(made.path.join("cache").is_symlink());
    // Not ignored, so not shared.
    assert!(!made.path.join("src").exists());
}

#[test]
fn an_archive_script_runs_only_when_accepted_and_can_stop_the_removal() {
    let scratch = Scratch::new("archive");
    let repository = scratch.repository();
    fs::write(
        repository.join("orca.yaml"),
        "scripts:\n  setup: echo hi\n  archive: |\n    echo \"$ORCA_WORKSPACE_NAME\" > \"$ORCA_ROOT_PATH/archived\"\n",
    )
    .expect("write");
    git(&repository, &["add", "orca.yaml"]);
    git(&repository, &["commit", "-q", "-m", "hooks", "--no-verify"]);
    let projects = Projects::open(Places {
        registry: scratch.0.join("registry.json"),
        worktrees: scratch.root(),
    })
    .expect("projects");
    let made = projects
        .create(&repository, &named("done"))
        .expect("create");

    let hooks = projects.hooks(&repository, &made.path).expect("hooks");
    assert_eq!(hooks.setup.as_deref(), Some("echo hi"));
    assert!(!hooks.trusted);
    assert!(!hooks.agent_waits_for_setup);
    // The `orca.yaml` of either checkout can ask an agent to wait for the setup.
    fs::write(
        made.path.join("orca.yaml"),
        "setupAgentStartupPolicy: wait-for-setup\n",
    )
    .expect("write");
    assert!(
        projects
            .hooks(&repository, &made.path)
            .expect("hooks")
            .agent_waits_for_setup
    );
    git(&made.path, &["checkout", "-q", "orca.yaml"]);
    let how = Removal::default();
    assert!(projects.remove(&repository, &made.path, how).is_err());
    assert!(made.path.exists() && !repository.join("archived").exists());

    projects
        .accept(&repository, hooks.commands())
        .expect("accept");
    assert!(
        projects
            .hooks(&repository, &made.path)
            .expect("hooks")
            .trusted
    );
    projects
        .remove(&repository, &made.path, how)
        .expect("remove");
    assert!(!made.path.exists());
    assert_eq!(
        fs::read_to_string(repository.join("archived")).expect("ran"),
        "done\n"
    );

    // Changed commands have to be accepted again.
    fs::write(
        repository.join("orca.yaml"),
        "scripts:\n  archive: exit 1\n",
    )
    .expect("write");
    let again = projects
        .create(&repository, &named("again"))
        .expect("create");
    let hooks = projects.hooks(&repository, &again.path).expect("hooks");
    assert!(!hooks.trusted);
    projects
        .accept(&repository, hooks.commands())
        .expect("accept");
    assert!(projects.remove(&repository, &again.path, how).is_err());
    assert!(again.path.exists());
    let skip = Removal {
        skip_archive: true,
        archive_must_succeed: false,
        ..how
    };
    projects
        .remove(&repository, &again.path, skip)
        .expect("remove");
}

#[test]
fn a_folder_without_git_is_a_workspace_of_its_own() {
    let scratch = Scratch::new("folder");
    let folder = scratch.0.join("notes");
    fs::create_dir_all(&folder).expect("directory");
    let projects = Projects::open(Places {
        registry: scratch.0.join("registry.json"),
        worktrees: scratch.root(),
    })
    .expect("projects");
    assert!(projects.add(&folder).expect("add").folder);

    let listed = projects.list();
    assert_eq!(listed[0].problem, None);
    assert_eq!(listed[0].worktrees.len(), 1);
    assert_eq!(listed[0].worktrees[0].path, folder);
    fs::write(folder.join("kept"), "words").expect("file");
    let first = projects.create(&folder, &named("x")).expect("first").path;
    let second = projects.create(&folder, &named("x")).expect("second").path;
    assert_ne!(first, second);
    // Each has a path of its own and the same files.
    assert_eq!(
        fs::read_to_string(second.join("kept")).expect("read"),
        "words"
    );
    let paths: Vec<_> = projects.list()[0]
        .worktrees
        .iter()
        .map(|w| w.path.clone())
        .collect();
    assert_eq!(paths, [folder.clone(), first.clone(), second.clone()]);
    projects
        .remove(&folder, &first, Removal::default())
        .expect("remove");
    assert!(!first.exists() && folder.join("kept").is_file());
    // The folder itself stays.
    assert!(
        projects
            .remove(&folder, &folder, Removal::default())
            .is_err()
    );
    assert!(folder.is_dir());
    projects.forget(&folder).expect("forget");
    assert_eq!(projects.list().len(), 0);
    assert!(fs::symlink_metadata(&second).is_err());
    assert!(folder.join("kept").is_file());
}

#[test]
fn the_files_of_a_workspace_are_found_with_and_without_git() {
    let scratch = Scratch::new("files");
    let repository = scratch.repository();
    fs::write(repository.join(".gitignore"), "/out\n/node_modules/\n").expect("write");
    fs::write(repository.join("out"), "x").expect("write");
    fs::write(repository.join("new"), "x").expect("write");
    fs::create_dir_all(repository.join("node_modules/a")).expect("directory");
    fs::write(repository.join("node_modules/a/b"), "x").expect("write");
    let found = orcxide_core::files(&repository);
    assert_eq!(found, [".gitignore", "first", "new", "out"]);

    let folder = scratch.0.join("plain");
    fs::create_dir_all(folder.join("deep")).expect("directory");
    fs::create_dir_all(folder.join("target")).expect("directory");
    fs::write(folder.join("deep/file"), "x").expect("write");
    fs::write(folder.join("target/built"), "x").expect("write");
    assert_eq!(orcxide_core::files(&folder), ["deep/file"]);
}

#[test]
fn what_the_user_says_about_a_workspace_is_kept_until_it_is_removed() {
    let scratch = Scratch::new("details");
    let repository = scratch.repository();
    let places = Places {
        registry: scratch.0.join("registry.json"),
        worktrees: scratch.root(),
    };
    let projects = Projects::open(places.clone()).expect("projects");
    projects.add(&repository).expect("add");
    let made = projects
        .create(&repository, &named("work"))
        .expect("create");
    let details = orcxide_core::Details {
        comment: Some("half done".to_owned()),
        status: orcxide_core::Status::IN_REVIEW,
        ..orcxide_core::Details::default()
    };
    projects
        .set_details(&made.path, details.clone())
        .expect("set");

    let reopened = Projects::open(places).expect("projects");
    assert_eq!(reopened.list()[0].details.get(&made.path), Some(&details));
    reopened
        .remove(&repository, &made.path, Removal::default())
        .expect("remove");
    let again = reopened
        .create(&repository, &named("work"))
        .expect("create");
    assert_eq!(reopened.list()[0].details.get(&again.path), None);
}

#[test]
fn a_sparse_worktree_has_only_the_asked_directories() {
    let scratch = Scratch::new("sparse");
    let repository = scratch.repository();
    for directory in ["docs", "src"] {
        fs::create_dir_all(repository.join(directory)).expect("directory");
        commit(&repository, &format!("{directory}/a"));
    }
    let mut wanted = named("part");
    wanted.sparse = vec!["docs".to_owned()];
    let made = create(&repository, &wanted, &scratch.root()).expect("create");
    assert!(made.path.join("docs/a").is_file());
    assert!(made.path.join("first").is_file());
    assert!(!made.path.join("src").exists());
    assert!(repository.join("src/a").is_file());

    let mut wanted = named("bad");
    wanted.sparse = vec!["../x".to_owned()];
    assert!(create(&repository, &wanted, &scratch.root()).is_err());
    assert_eq!(list(&repository).expect("list").len(), 2);
}

#[test]
fn what_a_removal_would_throw_away_is_said() {
    let scratch = Scratch::new("loss");
    let repository = scratch.repository();
    commit(&repository, "moved");
    fs::write(repository.join(".gitignore"), "*.log\nbuilt/\n").expect("write");
    git(&repository, &["add", ".gitignore"]);
    git(
        &repository,
        &["commit", "-q", "-m", "ignore", "--no-verify"],
    );
    let made = create(&repository, &named("work"), &scratch.root()).expect("create");
    assert_eq!(loss(&made.path).expect("loss"), Loss::default());

    fs::write(made.path.join("first"), "other").expect("write");
    git(&made.path, &["mv", "moved", "new name"]);
    fs::create_dir(made.path.join("notes")).expect("directory");
    fs::write(made.path.join("notes/one"), "one").expect("write");
    fs::write(made.path.join("run.log"), "log").expect("write");
    fs::create_dir(made.path.join("built")).expect("directory");
    fs::write(made.path.join("built/output"), "output").expect("write");

    let mut found = loss(&made.path).expect("loss");
    found.changed.sort();
    found.ignored.sort();
    assert_eq!(found.changed, ["first", "new name"]);
    assert_eq!(found.untracked, ["notes/"]);
    assert_eq!(found.ignored, ["built/", "run.log"]);
    assert_eq!(found.commits, 0);

    // Commits of a detached head are held by nothing else.
    git(&made.path, &["checkout", "-q", "--detach"]);
    git(&made.path, &["commit", "-q", "-m", "alone", "--no-verify"]);
    assert_eq!(loss(&made.path).expect("loss").commits, 1);

    let how = Removal {
        changes: Changes::Discard,
        ..Removal::default()
    };
    remove(&repository, &made.path, how).expect("remove");
    assert!(!made.path.exists());
}

/// The output of `git`, without the end of the line.
fn said(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn a_branch_of_a_remote_is_listed_checked_out_and_followed() {
    let scratch = Scratch::new("remote");
    let repository = scratch.repository();
    git(&scratch.0, &["clone", "-q", "repo", "copy"]);
    git(&repository, &["switch", "-q", "-c", "feature/login"]);
    commit(&repository, "login");
    git(&repository, &["switch", "-q", "main"]);
    let copy = scratch.0.join("copy");
    git(&copy, &["fetch", "-q"]);

    let found = branches(&copy).expect("branches");
    let of = |name: &str| found.iter().find(|b| b.name == name);
    assert!(of("main").is_some_and(|b| b.checked_out && b.of_remote.is_none()));
    let remote = of("origin/feature/login").expect("listed");
    assert_eq!(remote.of_remote.as_deref(), Some("feature/login"));
    assert!(of("origin/HEAD").is_none() && of("origin").is_none());

    let wanted = NewWorktree {
        name: "feature/login".to_owned(),
        branch: Some("feature/login".to_owned()),
        start: Some("origin/feature/login".to_owned()),
        ..NewWorktree::default()
    };
    let made = create(&copy, &wanted, &scratch.root()).expect("create");
    assert_eq!(made.branch.as_deref(), Some("feature/login"));
    assert_eq!(made.path, scratch.root().join("copy/feature-login"));
    assert!(made.path.join("login").exists());
    assert_eq!(
        said(&made.path, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/feature/login"
    );
    // A new branch from the base of another name follows nothing.
    let wanted = NewWorktree {
        start: Some("origin/feature/login".to_owned()),
        ..named("other")
    };
    let made = create(&copy, &wanted, &scratch.root()).expect("create");
    assert!(made.path.join("login").exists());
    assert_eq!(
        said(&made.path, &["config", "--get", "branch.other.merge"]),
        ""
    );
}

#[test]
fn a_branch_or_a_start_that_would_be_an_option_is_refused() {
    let scratch = Scratch::new("options");
    let repository = scratch.repository();
    for (branch, start) in [
        (Some("-f"), None),
        (Some("--orphan"), None),
        (Some("@{-1}"), None),
        (None, Some("--orphan")),
    ] {
        let wanted = NewWorktree {
            branch: branch.map(ToOwned::to_owned),
            start: start.map(ToOwned::to_owned),
            ..named("work")
        };
        assert!(
            create(&repository, &wanted, &scratch.root()).is_err(),
            "{wanted:?}"
        );
    }
    assert_eq!(list(&repository).expect("list").len(), 1);
}

#[test]
fn a_repository_is_cloned_and_a_failed_clone_leaves_nothing() {
    let scratch = Scratch::new("clone");
    let url = scratch.repository().display().to_string();
    let parent = scratch.0.join("projects");
    let go = AtomicBool::new(false);
    let cloned = clone_repository(&url, &parent, None, &go).expect("cloned");
    assert_eq!(cloned, parent.join("repo"));
    assert!(cloned.join("first").exists());

    // What is there is not written into.
    let taken = clone_repository(&url, &parent, None, &go).expect_err("taken");
    assert!(taken.to_string().contains("not an empty directory"));
    let beside = clone_repository(&url, &parent, Some("again"), &go).expect("cloned");
    assert!(beside.join("first").exists());

    let missing = format!("{url}-missing");
    let failed = clone_repository(&missing, &parent, None, &go).expect_err("no such");
    // What git says, in whatever language it speaks, names what it could not find.
    assert!(failed.to_string().contains("-missing"), "{failed}");
    let stopped = AtomicBool::new(true);
    assert!(clone_repository(&url, &parent, Some("stopped"), &stopped).is_err());
    let mut left: Vec<_> = fs::read_dir(&parent)
        .expect("read")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["again", "repo"]);
}

#[test]
fn a_url_or_a_name_that_would_be_an_option_or_lead_elsewhere_is_refused() {
    let scratch = Scratch::new("refused");
    let parent = scratch.0.join("projects");
    let url = scratch.repository().display().to_string();
    let go = AtomicBool::new(false);
    for bad in ["--upload-pack=touch x", "-u", "", "a\nb"] {
        assert!(clone_repository(bad, &parent, None, &go).is_err(), "{bad}");
    }
    for name in ["..", "a/b"] {
        assert!(clone_repository(&url, &parent, Some(name), &go).is_err());
        assert!(create_repository(&parent, name).is_err());
    }
    assert!(create_repository(Path::new("relative"), "x").is_err());
    assert!(!parent.exists() || fs::read_dir(&parent).expect("read").next().is_none());
    assert!(create_repository(&scratch.0, "repo").is_err());
    assert!(scratch.repository().join("first").exists());
}

#[test]
fn a_checkout_has_the_variables_of_its_project() {
    let scratch = Scratch::new("variables");
    let repository = scratch.repository();
    let projects = Projects::open(Places {
        registry: scratch.0.join("data/registry.json"),
        worktrees: scratch.0.join("workspaces"),
    })
    .expect("open");
    let listed = projects.add(&repository).expect("add");
    let settings = RepositorySettings {
        env: [("A", "1"), ("not a name", "2")]
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .into(),
        ..RepositorySettings::default()
    };
    projects
        .configure(&listed.path, "", settings)
        .expect("configure");
    let own = [("A".to_owned(), "1".to_owned())];
    assert_eq!(projects.environment(&listed.path), own);
    assert_eq!(projects.environment(&listed.path.join("src")), own);
    assert_eq!(projects.environment(&scratch.0.join("data")), []);
}

#[test]
fn the_settings_of_a_repository_say_where_from_and_where_its_worktrees_are_made() {
    let scratch = Scratch::new("settings");
    let repository = scratch.repository();
    git(&repository, &["branch", "older"]);
    commit(&repository, "second");
    let places = Places {
        registry: scratch.0.join("data/registry.json"),
        worktrees: scratch.0.join("workspaces"),
    };
    let projects = Projects::open(places.clone()).expect("open");
    let listed = projects.add(&repository).expect("add");
    let settings = RepositorySettings {
        base: Some(" older ".to_owned()),
        location: Some("../beside".into()),
        setup: Some("make setup".to_owned()),
        archive: Some("  ".to_owned()),
        agents_ask: true,
        ..RepositorySettings::default()
    };
    projects
        .configure(&listed.path, "Shown", settings)
        .expect("configure");
    let refused = RepositorySettings {
        base: Some("--upload-pack=x".to_owned()),
        ..RepositorySettings::default()
    };
    assert!(projects.configure(&listed.path, "", refused).is_err());

    // Read back from the file, without the blank text.
    let projects = Projects::open(places).expect("again");
    let kept = projects.list().remove(0).repository;
    assert_eq!(kept.name, "Shown");
    assert!(kept.settings.agents_ask);
    assert_eq!(kept.settings.base.as_deref(), Some("older"));
    assert_eq!(kept.settings.archive, None);

    let wanted = NewWorktree {
        name: "work".to_owned(),
        start: None,
        branch: None,
        sparse: Vec::new(),
        ..NewWorktree::default()
    };
    let made = projects.create(&listed.path, &wanted).expect("create");
    assert!(made.path.ends_with("beside/work"), "{:?}", made.path);
    assert_eq!(
        fs::read_dir(&made.path).expect("made").count(),
        fs::read_dir(&repository).expect("there").count() - 1,
        "it starts from the older branch, without the second file"
    );
    // A script of the settings needs no acceptance, and is the one that runs until something else is chosen.
    let hooks = projects.hooks(&listed.path, &made.path).expect("hooks");
    assert_eq!(hooks.setup.as_deref(), Some("make setup"));
    assert!(hooks.trusted);
    fs::write(made.path.join("orca.yaml"), "scripts:\n  setup: theirs\n").expect("write");
    let hooks = projects.hooks(&listed.path, &made.path).expect("hooks");
    assert_eq!(hooks.setup.as_deref(), Some("make setup"));
    assert!(hooks.trusted);
    // With "orca.yaml only", the script of the repository runs, once it is accepted.
    let shared = RepositorySettings {
        command_source: Some(CommandSource::SharedOnly),
        ..projects.list().remove(0).repository.settings
    };
    projects
        .configure(&listed.path, "Shown", shared)
        .expect("configure");
    let hooks = projects.hooks(&listed.path, &made.path).expect("hooks");
    assert_eq!(hooks.setup.as_deref(), Some("theirs"));
    assert!(!hooks.trusted);
    projects
        .accept(&listed.path, hooks.commands())
        .expect("accept");
    assert!(
        projects
            .hooks(&listed.path, &made.path)
            .expect("hooks")
            .trusted
    );
}

#[test]
fn a_new_branch_takes_the_prefix_and_the_directory_of_the_user() {
    let scratch = Scratch::new("prefs");
    let repository = scratch.repository();
    let places = Places {
        registry: scratch.0.join("registry.json"),
        worktrees: scratch.root(),
    };
    let projects = Projects::open(places).expect("projects");
    projects.add(&repository).expect("add");

    let mut wanted = named("one");
    wanted.prefix = BranchPrefix::Custom("/team//me/".to_owned());
    wanted.directory = Some(scratch.0.join("shared"));
    let made = projects.create(&repository, &wanted).expect("create");
    assert_eq!(made.branch.as_deref(), Some("team/me/one"));
    assert_eq!(made.path, scratch.0.join("shared/repo/one"));

    git(&repository, &["config", "github.user", "demo"]);
    let mut wanted = named("two");
    wanted.prefix = BranchPrefix::GitUsername;
    wanted.directory = Some(PathBuf::from(".trees"));
    let made = projects.create(&repository, &wanted).expect("create");
    assert_eq!(made.branch.as_deref(), Some("demo/two"));
    assert_eq!(made.path, repository.join(".trees/two"));

    // A branch that was asked for keeps its name.
    let mut wanted = named("three");
    wanted.prefix = BranchPrefix::GitUsername;
    wanted.branch = Some("as-asked".to_owned());
    let made = projects.create(&repository, &wanted).expect("create");
    assert_eq!(made.branch.as_deref(), Some("as-asked"));
}

#[test]
fn a_color_that_is_none_is_not_kept() {
    let root = std::env::temp_dir().join(format!("orcxide-color-{}", std::process::id()));
    std::fs::create_dir_all(root.join("folder")).expect("directory");
    let mut registry = orcxide_core::Registry::load(root.join("registry.json")).expect("registry");
    let added = registry.add(&root.join("folder")).expect("added");
    for (color, kept) in [("#22c55e", true), ("red", false), ("#zzzzzz", false)] {
        let settings = RepositorySettings {
            color: Some(color.to_owned()),
            hidden: true,
            ..RepositorySettings::default()
        };
        registry
            .configure(&added.path, "", settings)
            .expect("configure");
        let settings = registry.settings(&added.path);
        assert_eq!(settings.color.is_some(), kept, "{color}");
        assert!(settings.hidden);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_local_base_is_brought_up_only_without_work_of_its_own() {
    let scratch = Scratch::new("local-base");
    let (repository, remote) = (scratch.repository(), scratch.0.join("remote"));
    git(&scratch.0, &["clone", "-q", "--bare", "repo", "remote"]);
    let url = remote.to_str().expect("path");
    git(&repository, &["remote", "add", "origin", url]);
    git(&repository, &["fetch", "-q", "origin"]);
    let at = |revision: &str| {
        let said = Command::new("git")
            .args(["rev-parse", revision])
            .current_dir(&repository)
            .output()
            .expect("git");
        String::from_utf8_lossy(&said.stdout).trim().to_owned()
    };
    // The remote gets ahead of the local branch by one commit.
    let ahead = |file: &str| {
        let other = scratch.0.join("other");
        let _ = fs::remove_dir_all(&other);
        git(&scratch.0, &["clone", "-q", "remote", "other"]);
        git(&other, &["config", "user.name", "Test"]);
        git(&other, &["config", "user.email", "test@example.invalid"]);
        git(&other, &["config", "commit.gpgsign", "false"]);
        commit(&other, file);
        git(&other, &["push", "-q", "origin", "main"]);
    };
    let make = |name: &str, update_base: bool| {
        let wanted = NewWorktree {
            name: name.to_owned(),
            start: Some("origin/main".to_owned()),
            update_base,
            ..NewWorktree::default()
        };
        create(&repository, &wanted, &scratch.root()).expect("worktree");
    };

    ahead("one");
    let old = at("main");
    make("unasked", false);
    assert_eq!(at("main"), old);

    // Checked out and clean.
    make("clean", true);
    assert_eq!(at("main"), at("origin/main"));

    // Checked out with a change that is not committed.
    ahead("two");
    fs::write(repository.join("untracked"), "mine").expect("write");
    let old = at("main");
    make("dirty", true);
    assert_eq!(at("main"), old);

    // Not checked out anywhere.
    git(&repository, &["switch", "-q", "-c", "aside"]);
    make("elsewhere", true);
    assert_eq!(at("main"), at("origin/main"));

    // With a commit of its own.
    git(&repository, &["switch", "-q", "main"]);
    commit(&repository, "mine");
    git(&repository, &["switch", "-q", "aside"]);
    ahead("three");
    let old = at("main");
    make("apart", true);
    assert_eq!(at("main"), old);
}

#[test]
fn the_shared_paths_of_a_project_are_linked_kept_out_of_commits_and_go_with_the_worktree() {
    let scratch = Scratch::new("shared");
    let repository = scratch.repository();
    fs::write(repository.join(".gitignore"), "deps/\n.env\n").expect("write");
    git(&repository, &["add", ".gitignore"]);
    git(
        &repository,
        &["commit", "-q", "-m", "ignore", "--no-verify"],
    );
    fs::create_dir(repository.join("deps")).expect("directory");
    fs::write(repository.join("deps/lib"), "lib").expect("write");
    fs::write(repository.join(".env"), "A=1").expect("write");
    let projects = Projects::open(Places {
        registry: scratch.0.join("data/registry.json"),
        worktrees: scratch.root(),
    })
    .expect("open");
    let listed = projects.add(&repository).expect("add");
    let settings = RepositorySettings {
        shared_paths: ["/deps", ".env", "missing", "../outside", "deps"]
            .map(str::to_owned)
            .into(),
        ..RepositorySettings::default()
    };
    projects
        .configure(&listed.path, "", settings)
        .expect("configure");
    let kept = projects.list().remove(0).repository.settings.shared_paths;
    assert_eq!(kept, ["deps", ".env", "missing"]);

    let made = projects
        .create(&listed.path, &named("work"))
        .expect("create");
    let link = |name: &str| fs::read_link(made.path.join(name)).ok();
    assert_eq!(link("deps"), Some(listed.path.join("deps")));
    assert_eq!(link(".env"), Some(listed.path.join(".env")));
    assert!(made.path.join("missing").symlink_metadata().is_err());
    let exclude = listed.path.join(".git/info/exclude");
    let rules = || fs::read_to_string(&exclude).expect("exclude");
    assert!(rules().contains("\n/deps\n!/deps/\n"), "{}", rules());
    // Neither link is new to git, and neither is named as lost.
    let lost = loss(&made.path).expect("loss");
    assert_eq!(lost.untracked, Vec::<String>::new());
    assert_eq!(lost.ignored, Vec::<String>::new());

    let how = Removal {
        force: false,
        delete_branch: true,
        skip_archive: false,
        archive_must_succeed: false,
        changes: Changes::Keep,
    };
    projects
        .remove(&listed.path, &made.path, how)
        .expect("remove");
    assert!(!rules().contains("orcxide"), "{}", rules());
    assert!(listed.path.join("deps/lib").exists());
    assert!(listed.path.join(".env").exists());
}
