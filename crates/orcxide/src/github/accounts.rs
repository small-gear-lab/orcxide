// The binding of a login of `gh` to a project follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/github/accounts/account-binding.ts
//   src/main/github/accounts/gh-account-token.ts
//   src/main/github/accounts/auth-diagnose.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The logins of `gh`, and which of them the calls for a project use. A call for a bound project is given a token of
//! that login in its environment; `gh` itself keeps the login it has active.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use orcxide_core::{GithubAccount, Project};

/// A login that `gh auth status` lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub account: GithubAccount,
    /// The variable its token is from; such a login cannot be bound.
    pub variable: Option<String>,
}

/// How long a token is used before it is read again.
const KEPT: Duration = Duration::from_mins(5);

/// What `gh` would otherwise sign in with, or be pointed at.
const AMBIENT: [&str; 5] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
];

type Load = fn() -> Vec<Project>;

struct Bindings {
    /// The directories of bound projects: their checkouts and worktrees.
    directories: Vec<(PathBuf, GithubAccount)>,
    /// Reads the projects where nothing has told them yet, as in the command line.
    load: Option<Load>,
}

static BINDINGS: RwLock<Bindings> = RwLock::new(Bindings {
    directories: Vec::new(),
    load: None,
});

type Tokens = HashMap<(Vec<String>, GithubAccount), (String, Instant)>;

static TOKENS: Mutex<Option<Tokens>> = Mutex::new(None);

fn directories(projects: &[Project]) -> Vec<(PathBuf, GithubAccount)> {
    let bound = projects.iter().filter_map(|project| {
        let account = project.repository.settings.github_account.clone()?;
        Some((project, account))
    });
    bound
        .flat_map(|(project, account)| {
            std::iter::once(project.repository.path.clone())
                .chain(project.worktrees.iter().map(|w| w.path.clone()))
                .map(move |path| (path, account.clone()))
        })
        .collect()
}

/// Say what the projects are, each time they are read. What was said of the ones listed is replaced; a test has
/// several windows, which keep each to their own projects.
pub fn bind(projects: &[Project]) {
    let mut bindings = BINDINGS.write().unwrap_or_else(PoisonError::into_inner);
    let listed: Vec<&Path> = projects
        .iter()
        .flat_map(|p| {
            std::iter::once(p.repository.path.as_path())
                .chain(p.worktrees.iter().map(|w| w.path.as_path()))
        })
        .collect();
    bindings
        .directories
        .retain(|(path, _)| !listed.contains(&path.as_path()));
    bindings.directories.extend(directories(projects));
}

/// How the projects are read the first time a call needs them, where no window has told them.
pub fn read_with(load: Load) {
    BINDINGS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .load = Some(load);
}

/// The login bound to the project that `directory` is in.
#[must_use]
pub fn bound(directory: &Path) -> Option<GithubAccount> {
    let load = BINDINGS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .load
        .take();
    if let Some(load) = load {
        bind(&load());
    }
    let bindings = BINDINGS.read().unwrap_or_else(PoisonError::into_inner);
    let within = bindings
        .directories
        .iter()
        .filter(|(path, _)| directory.starts_with(path));
    let found = within
        .max_by_key(|(path, _)| path.components().count())
        .map(|(_, account)| account.clone());
    drop(bindings);
    found
}

/// The variable that gives `gh` a token for `host`.
fn variable(host: &str) -> &'static str {
    let host = host.to_lowercase();
    if host == "github.com" || host == "github.localhost" || host.ends_with(".ghe.com") {
        "GH_TOKEN"
    } else {
        "GH_ENTERPRISE_TOKEN"
    }
}

/// The token of `account`, as `gh` run as `program` has it.
///
/// # Errors
///
/// When that login is not to be had. No other login is used in its place.
pub fn token(program: &[String], account: &GithubAccount) -> Result<String, String> {
    let key = (program.to_vec(), account.clone());
    let kept = TOKENS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|tokens| tokens.get(&key).cloned());
    if let Some((token, read)) = kept
        && read.elapsed() < KEPT
    {
        return Ok(token);
    }
    let unavailable = || {
        crate::i18n::trf(
            "Bound GitHub account {} is unavailable on this computer.",
            &[&format!("{}@{}", account.user, account.host)],
        )
    };
    let (run, before) = program.split_first().ok_or_else(unavailable)?;
    let mut command = Command::new(run);
    command
        .args(before)
        .args(["auth", "token", "--user", &account.user])
        .args(["--hostname", &account.host])
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null());
    for name in AMBIENT {
        command.env_remove(name);
    }
    let output = command.output().map_err(|_| unavailable())?;
    let token = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || token.is_empty() {
        return Err(unavailable());
    }
    TOKENS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(key, (token.clone(), Instant::now()));
    Ok(token)
}

/// Sign `command`, a call of `program` at `directory`, in as the login bound there.
pub(super) fn apply(
    command: &mut Command,
    program: &[String],
    directory: &Path,
) -> Result<(), String> {
    let Some(account) = bound(directory) else {
        return Ok(());
    };
    let token = token(program, &account)?;
    for name in AMBIENT {
        command.env_remove(name);
    }
    command
        .env("GH_PROMPT_DISABLED", "1")
        .env(variable(&account.host), token);
    Ok(())
}

/// The logins in what `gh auth status` says. Those that failed are left out.
#[must_use]
pub fn logins(said: &str) -> Vec<Login> {
    let mut found: Vec<Login> = Vec::new();
    for line in said.lines() {
        let Some((_, rest)) = line.split_once("Logged in to ") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let (Some(host), Some("account" | "as"), Some(user)) =
            (words.next(), words.next(), words.next())
        else {
            continue;
        };
        let source = words.next().unwrap_or_default();
        let source = source.trim_matches(['(', ')']);
        let login = Login {
            account: GithubAccount {
                host: host.to_lowercase(),
                user: user.to_owned(),
            },
            variable: source.ends_with("_TOKEN").then(|| source.to_owned()),
        };
        found.push(login);
    }
    // gh lists a login of a variable beside the one of the same user that is kept; only the kept one binds.
    let kept: Vec<GithubAccount> = found
        .iter()
        .filter(|login| login.variable.is_none())
        .map(|login| login.account.clone())
        .collect();
    found.retain(|login| login.variable.is_none() || !kept.contains(&login.account));
    found
}

/// Ask `gh`, run as `program`, which logins it has.
///
/// # Errors
///
/// When it cannot be run or lists none.
pub fn list(program: &[String]) -> Result<Vec<Login>, String> {
    let (run, before) = program.split_first().ok_or("gh")?;
    let output = Command::new(run)
        .args(before)
        .args(["auth", "status"])
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{run}: {error}"))?;
    // It is on the standard error before gh 2.40, and it fails where one login of several does.
    let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
    said.push_str(&String::from_utf8_lossy(&output.stderr));
    let found = logins(&said);
    if found.is_empty() && !output.status.success() {
        return Err(said.trim().to_owned());
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orcxide_core::{GithubAccount, Project, Repository, RepositorySettings, TaskFolders};

    use super::{bind, bound, logins};

    fn account(host: &str, user: &str) -> GithubAccount {
        GithubAccount {
            host: host.to_owned(),
            user: user.to_owned(),
        }
    }

    #[test]
    fn the_logins_are_those_that_are_signed_in_and_kept_ones_come_alone() {
        let said = "github.com\n  ✓ Logged in to github.com account one (GH_TOKEN)\n  - Active account: true\n  \
                    ✓ Logged in to github.com account one (keyring)\n  ✓ Logged in to github.com account two \
                    (/home/a/.config/gh/hosts.yml)\n  X Failed to log in to github.com account three (default)\n\
                    git.example.com\n  ✓ Logged in to git.example.com as four (GH_ENTERPRISE_TOKEN)\n";
        let found: Vec<(String, Option<String>)> = logins(said)
            .into_iter()
            .map(|login| (login.account.user, login.variable))
            .collect();
        assert_eq!(
            found,
            [
                ("one".to_owned(), None),
                ("two".to_owned(), None),
                ("four".to_owned(), Some("GH_ENTERPRISE_TOKEN".to_owned())),
            ]
        );
    }

    #[test]
    fn a_bound_project_is_signed_in_by_a_token_of_its_login_and_no_other() {
        let root = std::env::temp_dir().join(format!("orcxide-gh-account-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let mut project = Project {
            repository: Repository {
                path: root.clone(),
                name: "repo".to_owned(),
                folder: false,
                settings: RepositorySettings::default(),
            },
            worktrees: Vec::new(),
            details: BTreeMap::new(),
            problem: None,
            task_folders: TaskFolders::default(),
        };
        project.repository.settings.github_account = Some(account("github.com", "two"));
        bind(std::slice::from_ref(&project));
        assert_eq!(bound(&root.join("src")), Some(account("github.com", "two")));
        // A script in place of gh: it prints a token for `two`, and says the variable it was run with.
        let script = r#"if [ "$1" = auth ]; then [ "$4" = two ] && echo secret-of-two || exit 1; else printf %s "$GH_TOKEN"; fi"#;
        let program = ["sh", "-c", script, "gh"].map(str::to_owned);
        let mut gh = crate::github::Gh::new(&program, root.clone());
        assert_eq!(gh.run(&["api"], None).expect("ran"), b"secret-of-two");
        project.repository.settings.github_account = Some(account("github.com", "gone"));
        bind(std::slice::from_ref(&project));
        gh.directory = root.clone();
        let refused = gh.run(&["api"], None).expect_err("no other login");
        assert!(refused.contains("gone@github.com"), "{refused}");
        project.repository.settings.github_account = None;
        bind(std::slice::from_ref(&project));
        assert_eq!(bound(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
