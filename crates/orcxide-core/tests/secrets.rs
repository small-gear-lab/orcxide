//! The secrets of a project, with programs that stand in for the keyring, `op` and `aws`.

#[path = "../../orcxide/src/stand_in.rs"]
mod stand_in;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use orcxide_core::{
    BOUND_PROJECT_VARIABLE, NewWorktree, Places, ProjectSecret, Projects, Removal,
    RepositorySettings, SECRET_GRANTS_VARIABLE, SecretSource, SecretTools, check_secrets,
};

/// A keyring of files beside the script, which also notes how it was called.
const KEYRING: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$@" >> "$here/called"
for name in "$@"; do :; done
case $1 in
    store) cat > "$here/kept-$name" ;;
    lookup) cat "$here/kept-$name" 2>/dev/null || exit 1 ;;
    clear) rm -f "$here/kept-$name" ;;
esac
"#;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(directory: &Path, arguments: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(arguments)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .expect("git");
    assert!(status.success(), "git {arguments:?}");
}

fn secret(name: &str, source: Option<SecretSource>) -> ProjectSecret {
    ProjectSecret {
        name: name.to_owned(),
        source,
    }
}

/// A bot bound to the project gets the secrets it was granted, wherever its chat works.
fn a_bound_bot_gets_only_the_granted(projects: &Projects, listed: &Path, root: &Path) {
    let asked = |grants: &str| {
        projects.terminal_environment(
            Some(root),
            &[
                (
                    BOUND_PROJECT_VARIABLE.to_owned(),
                    listed.to_string_lossy().into_owned(),
                ),
                (SECRET_GRANTS_VARIABLE.to_owned(), grants.to_owned()),
            ],
        )
    };
    let names = |given: Vec<(String, String)>| -> Vec<String> {
        given.into_iter().map(|(name, _)| name).collect()
    };
    let all = names(projects.environment(listed));
    let granted = names(asked("TOKEN"));
    assert!(granted.contains(&"TOKEN".to_owned()));
    assert_eq!(granted.len(), names(asked("")).len() + 1);
    assert!(granted.len() < all.len());
}

#[test]
fn the_secrets_of_a_project_are_given_to_it_and_written_nowhere() {
    let root = std::env::temp_dir().join(format!("orcxide-core-secrets-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("repo")).expect("directory");
    let scratch = Scratch(root.canonicalize().expect("canonical"));
    let root = &scratch.0;
    let repository = root.join("repo");
    git(&repository, &["init", "-q", "-b", "main"]);
    git(
        &repository,
        &["commit", "-q", "--allow-empty", "-m", "first"],
    );
    stand_in::write(root.join("secret-tool"), KEYRING);
    stand_in::write(root.join("op"), "#!/bin/sh\nprintf from-op\n");
    stand_in::write(
        root.join("aws"),
        "#!/bin/sh\necho '{\"key\":\"from-aws\"}'\n",
    );
    let tools = SecretTools {
        secret_tool: root.join("secret-tool"),
        op: root.join("op"),
        aws: root.join("aws"),
    };
    let registry = root.join("data/projects.json");
    let projects = Projects::open(Places {
        registry: registry.clone(),
        worktrees: root.join("workspaces"),
    })
    .expect("open")
    .with_secret_tools(tools.clone());
    let listed = projects.add(&repository).expect("add");

    tools
        .store(&listed.path, "TOKEN", "typed-value")
        .expect("kept");
    let secrets = vec![
        secret("TOKEN", Some(SecretSource::Value)),
        secret(
            "FROM_OP",
            Some(SecretSource::OnePassword {
                reference: "op://vault/item/field".to_owned(),
                account: String::new(),
            }),
        ),
        secret(
            "FROM_AWS",
            Some(SecretSource::AwsSecretsManager {
                secret_id: "prod/app".to_owned(),
                json_key: "key".to_owned(),
                region: String::new(),
                profile: String::new(),
            }),
        ),
        secret("UNSET", None),
        secret("LD_PRELOAD", Some(SecretSource::Value)),
    ];
    let settings = RepositorySettings {
        archive: Some("echo \"$TOKEN\" >&2; exit 1".to_owned()),
        secrets,
        ..RepositorySettings::default()
    };
    projects
        .configure(&listed.path, "", settings)
        .expect("configure");

    let given = [
        ("FROM_AWS", "from-aws"),
        ("FROM_OP", "from-op"),
        ("TOKEN", "typed-value"),
    ]
    .map(|(n, v)| (n.to_owned(), v.to_owned()));
    assert_eq!(projects.environment(&listed.path), given);
    let kept = projects.list().remove(0).repository.settings.secrets;
    assert_eq!(kept.len(), 4, "no secret takes a reserved name");
    let checked = check_secrets(&tools, &listed.path, &kept);
    let ready: Vec<bool> = checked.iter().map(|(_, result)| result.is_ok()).collect();
    assert_eq!(ready, [true, true, true, false]);

    // The values are not in the file, nor on a command line, nor in what a failing script says.
    let written = fs::read_to_string(&registry).expect("the registry");
    let called = fs::read_to_string(root.join("called")).expect("calls");
    for value in ["typed-value", "from-op", "from-aws"] {
        assert!(
            !written.contains(value) && !called.contains(value),
            "{value}"
        );
    }
    let permissions = fs::metadata(&registry).expect("there").permissions();
    assert_eq!(permissions.mode() & 0o777, 0o600);
    let wanted = NewWorktree {
        name: "work".to_owned(),
        ..NewWorktree::default()
    };
    let made = projects.create(&listed.path, &wanted).expect("create");
    let failed = projects
        .remove(&listed.path, &made.path, Removal::default())
        .expect_err("the script fails")
        .to_string();
    assert!(
        failed.contains("***") && !failed.contains("typed-value"),
        "{failed}"
    );

    a_bound_bot_gets_only_the_granted(&projects, &listed.path, root);
    projects.forget(&listed.path).expect("forget");
    assert!(!root.join("kept-TOKEN").exists(), "the keyring is cleared");
}

#[test]
fn a_keyring_that_refuses_is_said_and_keeps_nothing() {
    let tools = SecretTools {
        secret_tool: "/nonexistent/secret-tool".into(),
        ..SecretTools::default()
    };
    assert!(tools.store(Path::new("/p"), "A", "x").is_err());
}
