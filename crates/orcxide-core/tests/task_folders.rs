//! Task folders, against real repositories made for each test.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{
    Changes, MANIFEST, NewWorktree, Places, ProjectMember, Projects, Removal, RepositorySettings,
    TaskFolder, rename_along,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-task-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        Self(root.canonicalize().expect("canonical"))
    }

    /// A repository at `path` below the scratch directory, with one commit on `main`.
    fn repository(&self, path: &str) -> PathBuf {
        let directory = self.0.join(path);
        fs::create_dir_all(&directory).expect("directory");
        git(&directory, &["init", "-q", "-b", "main"]);
        git(&directory, &["config", "user.name", "Test"]);
        git(
            &directory,
            &["config", "user.email", "test@example.invalid"],
        );
        git(&directory, &["config", "commit.gpgsign", "false"]);
        commit(&directory, "first");
        directory
    }

    fn projects(&self) -> Projects {
        Projects::open(Places {
            registry: self.0.join("registry.json"),
            worktrees: self.0.join("workspaces"),
        })
        .expect("opened")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git");
    assert!(output.status.success(), "git {arguments:?}: {output:?}");
    String::from_utf8(output.stdout).expect("text")
}

fn commit(directory: &Path, file: &str) {
    fs::write(directory.join(file), file).expect("write");
    git(directory, &["add", file]);
    git(directory, &["commit", "-q", "-m", file, "--no-verify"]);
}

fn member(path: &Path, folder: bool) -> ProjectMember {
    ProjectMember {
        path: path.to_owned(),
        folder,
        ..ProjectMember::default()
    }
}

fn set_members(projects: &Projects, project: &Path, members: Vec<ProjectMember>) {
    let settings = RepositorySettings {
        members,
        ..RepositorySettings::default()
    };
    projects.configure(project, "", settings).expect("set");
}

fn named(name: &str) -> NewWorktree {
    NewWorktree {
        name: name.to_owned(),
        ..NewWorktree::default()
    }
}

fn folder_of(projects: &Projects, workspace: &Path) -> Option<TaskFolder> {
    projects
        .list()
        .into_iter()
        .find_map(|project| project.task_folders.get(workspace).cloned())
}

const fn removal(force: bool, changes: Changes) -> Removal {
    Removal {
        force,
        delete_branch: true,
        skip_archive: false,
        archive_must_succeed: false,
        changes,
    }
}

fn branches(repository: &Path) -> String {
    git(repository, &["branch", "--format=%(refname:short)"])
}

/// A project `web` with `api` as its second repository, and a task folder of them.
fn two(scratch: &Scratch) -> (Projects, PathBuf, PathBuf, PathBuf) {
    let web = scratch.repository("web");
    let api = scratch.repository("api");
    let projects = scratch.projects();
    projects.add(&web).expect("added");
    projects.add(&api).expect("added");
    set_members(&projects, &web, vec![member(&api, false)]);
    let made = projects.create(&web, &named("work")).expect("made");
    (projects, web, api, made.path)
}

#[test]
fn a_task_folder_has_a_worktree_of_each_repository_and_is_removed_again() {
    let scratch = Scratch::new("make");
    let (projects, web, api, workspace) = two(&scratch);
    let root = scratch.0.join("workspaces/web/work");
    assert_eq!(workspace, root.join("web"));
    assert_eq!(
        fs::read_to_string(root.join("api/first")).expect("read"),
        "first"
    );
    assert!(root.join(MANIFEST).is_file());
    let folder = folder_of(&projects, &workspace).expect("kept");
    assert_eq!(folder.root, root);
    assert_eq!(folder.members.len(), 2);
    assert!(branches(&api).contains("work"));
    // The checkout of the second is part of the workspace, not one of its project.
    let listed = projects.list();
    let of_api = listed
        .iter()
        .find(|p| p.repository.path == api)
        .expect("api");
    assert_eq!(of_api.worktrees.len(), 1);
    assert!(
        projects
            .remove(&api, &root.join("api"), removal(true, Changes::Keep))
            .is_err()
    );
    projects
        .remove(&web, &workspace, removal(false, Changes::Keep))
        .expect("removed");
    assert!(!root.exists());
    assert!(!branches(&api).contains("work"));
    assert!(!branches(&web).contains("work"));
    assert_eq!(folder_of(&projects, &workspace), None);
}

#[test]
fn work_in_any_repository_keeps_the_whole_folder() {
    let scratch = Scratch::new("dirty");
    let (projects, web, api, workspace) = two(&scratch);
    let root = scratch.0.join("workspaces/web/work");
    fs::write(root.join("api/draft"), "x").expect("write");
    let losses =
        orcxide_core::member_losses(&folder_of(&projects, &workspace).expect("kept"), &workspace);
    assert_eq!(losses[0].1.as_ref().expect("read").untracked, ["draft"]);
    // Neither without word of it, nor with word of the workspace's own changes alone.
    for changes in [Changes::Keep, Changes::Discard] {
        let refused = projects.remove(&web, &workspace, removal(false, changes));
        assert!(refused.unwrap_err().to_string().contains("api"));
        assert!(root.join("api/draft").is_file() && workspace.is_dir());
    }
    projects
        .remove(&web, &workspace, removal(true, Changes::Keep))
        .expect("removed");
    assert!(!root.exists());
    // Commits that are nowhere else stay on their branch.
    let made = projects.create(&web, &named("more")).expect("made");
    let checkout = made.path.parent().expect("root").join("api");
    commit(&checkout, "second");
    projects
        .remove(&web, &made.path, removal(false, Changes::Keep))
        .expect("removed");
    assert!(branches(&api).contains("more"));
}

#[test]
fn commits_on_no_branch_get_one_and_other_files_stay() {
    let scratch = Scratch::new("detached");
    let (projects, web, api, workspace) = two(&scratch);
    let root = scratch.0.join("workspaces/web/work");
    let checkout = root.join("api");
    git(&checkout, &["checkout", "-q", "--detach"]);
    commit(&checkout, "loose");
    let head = git(&checkout, &["rev-parse", "HEAD"]);
    fs::write(root.join("notes.md"), "keep me").expect("write");
    projects
        .remove(&web, &workspace, removal(false, Changes::Keep))
        .expect("removed");
    let kept = format!("detached-api-{}", &head[..7]);
    assert_eq!(git(&api, &["rev-parse", &kept]), head);
    assert_eq!(
        fs::read_to_string(root.join("notes.md")).expect("read"),
        "keep me"
    );
    assert!(!root.join(MANIFEST).exists() && !checkout.exists());
}

#[test]
fn a_checkout_that_was_replaced_is_not_removed() {
    let scratch = Scratch::new("replaced");
    let (projects, web, api, workspace) = two(&scratch);
    let root = scratch.0.join("workspaces/web/work");
    fs::rename(root.join("api"), scratch.0.join("moved")).expect("moved");
    fs::create_dir(root.join("api")).expect("directory");
    git(&root.join("api"), &["init", "-q"]);
    let refused = projects.remove(&web, &workspace, removal(true, Changes::Keep));
    assert!(refused.unwrap_err().to_string().contains("identity"));
    assert!(root.join("api/.git").is_dir() && workspace.is_dir());
    // What is left can be tried again.
    assert_eq!(
        folder_of(&projects, &workspace)
            .expect("kept")
            .members
            .len(),
        2
    );
    drop(api);
}

#[test]
fn a_repository_that_cannot_take_the_branch_leaves_nothing_behind() {
    let scratch = Scratch::new("refused");
    let web = scratch.repository("web");
    let api = scratch.repository("api");
    let projects = scratch.projects();
    projects.add(&web).expect("added");
    set_members(&projects, &web, vec![member(&api, false)]);
    git(&api, &["branch", "work"]);
    let refused = projects.create(&web, &named("work")).unwrap_err();
    assert!(refused.to_string().contains("already exists in \"api\""));
    assert!(!scratch.0.join("workspaces/web/work").exists());
    assert_eq!(branches(&web), "main\n");
    // A base that is not there, found after the project's own checkout was made.
    let mut wanted = named("other");
    wanted.member_bases.insert(api, "gone".to_owned());
    let refused = projects.create(&web, &wanted).unwrap_err();
    assert!(refused.to_string().contains("\"gone\""), "{refused}");
    assert!(!scratch.0.join("workspaces/web/other").exists());
    assert_eq!(branches(&web), "main\n");
}

#[test]
fn repositories_can_be_left_out_and_start_where_chosen() {
    let scratch = Scratch::new("choose");
    let web = scratch.repository("web");
    let api = scratch.repository("api");
    let docs = scratch.repository("docs");
    git(&docs, &["checkout", "-q", "-b", "next"]);
    commit(&docs, "newer");
    git(&docs, &["checkout", "-q", "main"]);
    let projects = scratch.projects();
    projects.add(&web).expect("added");
    let members = vec![member(&api, false), member(&docs, false)];
    set_members(&projects, &web, members);
    let mut wanted = named("work");
    wanted.members = Some(vec![web.clone(), docs.clone()]);
    wanted.member_bases.insert(docs, "next".to_owned());
    let made = projects.create(&web, &wanted).expect("made");
    let root = made.path.parent().expect("root");
    assert!(!root.join("api").exists());
    assert!(root.join("docs/newer").is_file());
}

#[test]
fn a_folder_of_repositories_becomes_a_folder_of_their_worktrees() {
    let scratch = Scratch::new("folder");
    let shop = scratch.0.join("shop");
    let web = scratch.repository("shop/web");
    let api = scratch.repository("shop/services/api");
    fs::write(shop.join("README.md"), "about").expect("write");
    fs::create_dir_all(shop.join("docs")).expect("directory");
    fs::write(shop.join("docs/a.md"), "a").expect("write");
    fs::write(shop.join("services/notes"), "n").expect("write");
    let projects = scratch.projects();
    projects.add(&shop).expect("added");
    set_members(
        &projects,
        &shop,
        vec![member(&web, false), member(&api, false)],
    );
    let made = projects.create(&shop, &named("Work")).expect("made");
    let root = scratch.0.join("workspaces/shop/work");
    assert_eq!(made.path, root);
    assert!(root.join("web/first").is_file() && root.join("services/api/first").is_file());
    for linked in ["README.md", "docs/a.md", "services/notes"] {
        let found = fs::symlink_metadata(root.join(linked)).expect("linked");
        assert!(found.is_symlink(), "{linked}");
    }
    let listed = projects.list();
    let of_shop = listed
        .iter()
        .find(|p| p.repository.path == shop)
        .expect("shop");
    assert!(of_shop.worktrees.iter().any(|w| w.path == root));
    projects
        .remove(&shop, &root, removal(false, Changes::Keep))
        .expect("removed");
    assert!(!root.exists());
    assert_eq!(
        fs::read_to_string(shop.join("docs/a.md")).expect("read"),
        "a"
    );
    assert!(web.join("first").is_file() && api.join("first").is_file());
    assert_eq!(git(&web, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_branch_that_was_renamed_along_goes_with_the_folder() {
    let scratch = Scratch::new("renamed");
    let (projects, web, api, workspace) = two(&scratch);
    // As a workspace that was named by a creature is after the first request.
    let root = scratch.0.join("workspaces/web/work");
    git(&workspace, &["branch", "-m", "fix-login"]);
    git(&root.join("api"), &["branch", "-m", "work", "Seahorse"]);
    assert!(rename_along(&root.join("api"), "Seahorse", "fix-login").expect("renamed"));
    assert!(!rename_along(&root.join("api"), "Seahorse", "other").expect("kept"));
    projects
        .remove(&web, &workspace, removal(false, Changes::Keep))
        .expect("removed");
    assert_eq!(branches(&api), "main\n");
}
