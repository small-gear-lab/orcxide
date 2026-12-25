//! The rules on a repository in a temporary directory.

use std::process::Command;
use std::sync::Arc;

use orcxide_core::{NewWorktree, Projects};

use super::*;
use crate::cli::orca::test_call;

fn git(directory: &Path, words: &[&str]) {
    let done = Command::new("git")
        .current_dir(directory)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(words)
        .output()
        .expect("git");
    assert!(done.status.success(), "{words:?}: {done:?}");
}

#[test]
fn what_the_rules_match_is_removed_only_with_force_and_the_rest_is_kept() {
    let root = std::env::temp_dir().join(format!("orcxide-cleanup-cli-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repository = root.join("repository");
    fs::create_dir_all(&repository).expect("directory");
    let root = root.canonicalize().expect("path");
    let repository = root.join("repository");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    let places = Places {
        registry: root.join("registry.json"),
        worktrees: root.join("worktrees"),
    };
    let projects = Projects::open(places.clone()).expect("projects");
    let repositories = Repositories::Local(Some(Arc::new(projects)));
    repositories
        .change(Change::Add(repository.clone()))
        .expect("added");
    let made = |name: &str| {
        let wanted = NewWorktree {
            name: name.to_owned(),
            ..NewWorktree::default()
        };
        let repository = repository.clone();
        repositories
            .change(Change::Create { repository, wanted })
            .expect("worktree")
    };
    let (done, changed) = (made("done"), made("changed"));
    fs::write(changed.join("new"), "work").expect("write");
    let rules = CleanupConfig {
        idle_days: 0,
        // Every rule off, the one of the workspaces of bots too.
        ..CleanupConfig::off()
    };
    let mut world = World {
        repositories,
        rules,
        places,
        client: None,
    };
    let call = |words: &[&str]| test_call("workspace cleanup run", &root, words);

    // With no rule on, nothing is removed, and nothing is asked.
    let nothing = remove(&call(&[]), &world).expect("ran");
    assert_eq!(nothing.text, "Nothing was removed.");
    let shown = previewed(&world.look().expect("look")).text;
    assert!(
        shown.contains(&format!("keep\t{}\trule off", done.display())),
        "{shown}"
    );

    world.rules.enabled = true;
    let refused = remove(&call(&[]), &world).err().expect("refused");
    assert_eq!(refused.code, "confirmation_required");
    assert!(refused.message.contains(&done.display().to_string()));
    assert!(done.is_dir());

    let ran = remove(&call(&["--force"]), &world).expect("ran");
    assert_eq!(ran.text, format!("removed {}", done.display()));
    assert!(!done.exists() && changed.join("new").exists());
    let log = fs::read_to_string(world.log()).expect("log");
    assert!(
        log.ends_with(&format!("removed {}\n", done.display())),
        "{log}"
    );
    let shown = previewed(&world.look().expect("look")).text;
    assert!(shown.contains("uncommitted changes"), "{shown}");

    // A draft that was typed there keeps a worktree.
    let other = {
        let wanted = NewWorktree {
            name: "drafted".to_owned(),
            ..NewWorktree::default()
        };
        let repository = repository.clone();
        world
            .repositories
            .change(Change::Create { repository, wanted })
            .expect("worktree")
    };
    let drafts = root.join("drafts");
    fs::create_dir_all(&drafts).expect("directory");
    let draft = json!({"workspace": other, "path": other.join("a")});
    fs::write(drafts.join("1.json"), draft.to_string()).expect("write");
    let shown = previewed(&world.look().expect("look")).text;
    assert!(
        shown.contains(&format!("keep\t{}\tin use", other.display())),
        "{shown}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn each_rule_has_its_own_key() {
    let root = std::env::temp_dir().join(format!("orcxide-cleanup-keys-{}", std::process::id()));
    let file = root.join("config.toml");
    fs::create_dir_all(&root).expect("directory");
    for (rule, _) in RULES {
        let words = ["--rule", rule, "--on", "--force"];
        set_in(
            &test_call("workspace cleanup rules set", &root, &words),
            &file,
        )
        .expect("set");
    }
    let text = fs::read_to_string(&file).expect("read");
    let config: Config = toml::from_str(&text).expect("configuration");
    let rules = config.cleanup.rules(Path::new("/r"));
    assert!(rules.bot_workspaces && rules.merged && rules.orchestration_workers);
    assert!(rules.unchanged.is_some() && rules.inactive.is_some());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_rule_is_turned_on_only_with_force_and_the_rest_of_the_file_stays() {
    let root = std::env::temp_dir().join(format!("orcxide-cleanup-set-{}", std::process::id()));
    let file = root.join("config.toml");
    fs::create_dir_all(&root).expect("directory");
    fs::write(&file, "# mine\n[cleanup]\nidle_days = 3\n").expect("write");
    let call = |words: &[&str]| test_call("workspace cleanup rules set", &root, words);
    let refused = set_in(&call(&["--rule", "inactive", "--on"]), &file);
    assert_eq!(refused.err().map(|f| f.code), Some("confirmation_required"));
    assert!(set_in(&call(&["--rule", "nothing", "--on", "--force"]), &file).is_err());
    assert!(set_in(&call(&["--rule", "inactive"]), &file).is_err());
    set_in(&call(&["--rule", "inactive", "--on", "--force"]), &file).expect("set");
    let text = fs::read_to_string(&file).expect("read");
    assert_eq!(text, "# mine\n[cleanup]\nidle_days = 3\nenabled = true\n");
    set_in(&call(&["--rule", "inactive", "--off"]), &file).expect("set");
    let text = fs::read_to_string(&file).expect("read");
    assert!(text.contains("enabled = false"), "{text}");
    let _ = fs::remove_dir_all(&root);
}
