// Which file of Claude Code is written, its keys and how it is replaced follow Orca
// (https://github.com/stablyai/orca), commit 482c3f763:
//   src/main/claude/configuration/claude-folder-trust-file.ts
//   src/main/claude/configuration/claude-folder-trust-file-async.ts
//   src/main/claude/configuration/claude-global-config-creation.ts
//   src/main/claude/configuration/claude-global-config-lock.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Answer the trust question of Claude Code for a workspace before it is asked: `hasTrustDialogAccepted` of the
//! folder in the configuration of Claude Code. Nothing else of that file is changed, and a file that cannot be read
//! as it is stays as it is.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use orcxide_core::Repository;
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization as _;

const ACCEPTED: &str = "hasTrustDialogAccepted";
const CONFIG_DIRECTORY: &str = "CLAUDE_CONFIG_DIR";
/// How long to wait each time Claude Code holds the lock of its file.
const WAITS: [u64; 4] = [50, 100, 200, 250];

/// Where Claude Code of the user looks for its configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeHome {
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`.
    pub config_directory: Option<PathBuf>,
    /// `CLAUDE_CODE_CUSTOM_OAUTH_URL` is set.
    pub custom_oauth: bool,
}

impl ClaudeHome {
    /// That of the environment of this process; none in tests, which give their own.
    #[must_use]
    pub fn of_user() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        Some(Self {
            home: PathBuf::from(set("HOME")?),
            config_directory: set(CONFIG_DIRECTORY).map(PathBuf::from),
            custom_oauth: set("CLAUDE_CODE_CUSTOM_OAUTH_URL").is_some(),
        })
    }

    /// The file that Claude Code reads when it is started in `directory` with `environment` added.
    fn config_file(&self, environment: &[(String, String)], directory: &Path) -> PathBuf {
        let set = |wanted: &str| {
            let found = environment.iter().rev().find(|(name, _)| name == wanted);
            found
                .map(|(_, value)| value.as_str())
                .filter(|v| !v.is_empty())
        };
        let home = set("HOME").map_or_else(|| self.home.clone(), PathBuf::from);
        let chosen = set(CONFIG_DIRECTORY)
            .map(PathBuf::from)
            .or_else(|| self.config_directory.clone())
            .map(|chosen| directory.join(chosen));
        let custom = self.custom_oauth || set("CLAUDE_CODE_CUSTOM_OAUTH_URL").is_some();
        let suffix = if custom { "-custom-oauth" } else { "" };
        let primary = chosen
            .as_ref()
            .unwrap_or(&home)
            .join(format!(".claude{suffix}.json"));
        let legacy = chosen
            .unwrap_or_else(|| home.join(".claude"))
            .join(".config.json");
        // As Claude Code chooses between them.
        let preferred = fs::metadata(&legacy).is_ok_and(|file| {
            let writable = file.permissions().mode() & 0o222 != 0;
            file.is_file() && (file.len() > 0 || (writable && !primary.exists()))
        });
        if preferred { legacy } else { primary }
    }
}

/// The path as Claude Code writes it in its keys.
fn key(path: &Path) -> String {
    let mut plain = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            other => plain.push(other),
        }
    }
    plain.to_string_lossy().nfc().collect()
}

/// Mark the folders as trusted. False when they all are already.
fn accept(config: &mut Map<String, Value>, keys: &[String]) -> Result<bool, String> {
    let projects = config.entry("projects").or_insert_with(|| json!({}));
    let projects = projects
        .as_object_mut()
        .ok_or("`projects` is not an object")?;
    let mut changed = false;
    for key in keys {
        let entry = projects.entry(key.clone()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        if entry[ACCEPTED] != true {
            entry[ACCEPTED] = true.into();
            changed = true;
        }
    }
    Ok(changed)
}

fn said(path: &Path, error: &io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// The lock Claude Code takes on its configuration: a directory beside it.
struct Lock(PathBuf);

impl Lock {
    fn take(config: &Path) -> Result<Self, String> {
        let mut name = config.as_os_str().to_owned();
        name.push(".lock");
        let path = PathBuf::from(name);
        let mut waits = WAITS.into_iter();
        loop {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let wait = waits
                        .next()
                        .ok_or_else(|| format!("{}: held by another", path.display()))?;
                    sleep(Duration::from_millis(wait));
                }
                Err(error) => return Err(said(&path, &error)),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // One that stays is taken over by Claude Code after a while.
        let _ = fs::remove_dir(&self.0);
    }
}

/// A new file beside `target`, removed when it was not moved in its place.
struct Staged(PathBuf);

impl Staged {
    fn write(target: &Path, mode: u32, text: &str) -> Result<Self, String> {
        let mut name = target.as_os_str().to_owned();
        name.push(format!(".orcxide-trust-{}.tmp", std::process::id()));
        let staged = Self(PathBuf::from(name));
        let written = (|| {
            let _ = fs::remove_file(&staged.0);
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&staged.0)?;
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })();
        written.map_err(|error| said(&staged.0, &error))?;
        Ok(staged)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn text(config: &Map<String, Value>) -> Result<String, String> {
    let text = serde_json::to_string_pretty(config).map_err(|error| error.to_string())?;
    Ok(format!("{text}\n"))
}

/// What the file holds with the folders accepted, and the file that is to be replaced; nothing to do without one.
fn changed(file: &Path, keys: &[String]) -> Result<Option<(PathBuf, u32, String)>, String> {
    // A link is followed, so that it stays one.
    let target = fs::canonicalize(file).map_err(|error| said(file, &error))?;
    let found = fs::metadata(&target).map_err(|error| said(&target, &error))?;
    if !found.is_file() {
        return Err(format!("{}: not a file", target.display()));
    }
    let read = fs::read_to_string(&target).map_err(|error| said(&target, &error))?;
    let mut config: Map<String, Value> =
        serde_json::from_str(read.strip_prefix('\u{feff}').unwrap_or(&read))
            .map_err(|error| format!("{}: {error}", target.display()))?;
    if !accept(&mut config, keys).map_err(|error| format!("{}: {error}", target.display()))? {
        return Ok(None);
    }
    Ok(Some((
        target,
        found.permissions().mode() & 0o777,
        text(&config)?,
    )))
}

/// Claude Code restores a configuration that is gone from such a copy: a new one would stand in its way.
fn has_backup(file: &Path) -> bool {
    let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else {
        return false;
    };
    let prefix = format!("{}.backup", name.to_string_lossy());
    let kept = [
        folder.to_owned(),
        folder.join("backups"),
        folder.join(".claude/backups"),
    ];
    kept.iter()
        .filter_map(|directory| fs::read_dir(directory).ok())
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
}

/// Write a configuration that is not there, for the user alone. Its folder is not made, and one that appears
/// meanwhile is not replaced.
fn create(file: &Path, keys: &[String]) -> Result<(), String> {
    if has_backup(file) || !file.parent().is_some_and(Path::is_dir) {
        return Ok(());
    }
    let mut config = Map::new();
    accept(&mut config, keys)?;
    let staged = Staged::write(file, 0o600, &text(&config)?)?;
    let _lock = Lock::take(file)?;
    // A link publishes the whole file at once and refuses a name that is taken.
    fs::hard_link(&staged.0, file).map_err(|error| said(file, &error))
}

/// The primary checkout of the workspace at `directory`: a linked worktree names it in its `.git` file.
fn checkout_of(directory: &Path) -> PathBuf {
    let linked = fs::read_to_string(directory.join(".git"))
        .ok()
        .and_then(|text| {
            let kept = directory.join(text.strip_prefix("gitdir:")?.trim());
            let worktrees = kept.parent()?;
            let git = worktrees
                .parent()
                .filter(|_| worktrees.ends_with("worktrees"))?;
            Some(git.parent()?.to_owned())
        });
    linked.unwrap_or_else(|| directory.to_owned())
}

/// Before Claude Code is started in `directory`: trust it, when it is a workspace of a project that does not leave
/// the question to the agent. Other folders, the home folder among them, are left to be asked about.
///
/// # Errors
///
/// As [`trust`].
pub fn before_start<'a>(
    claude: &ClaudeHome,
    repositories: impl IntoIterator<Item = &'a Repository>,
    environment: &[(String, String)],
    directory: &Path,
) -> Result<(), String> {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let checkout = real(&checkout_of(directory));
    let project = repositories
        .into_iter()
        .find(|repository| real(&repository.path) == checkout);
    if project.is_none_or(|project| project.settings.agents_ask) {
        return Ok(());
    }
    trust(claude, environment, directory)
}

/// Mark `directory` as trusted for Claude Code started there with `environment` added.
///
/// # Errors
///
/// When the configuration cannot be read as it is or written; it is then left, and Claude Code asks.
pub fn trust(
    claude: &ClaudeHome,
    environment: &[(String, String)],
    directory: &Path,
) -> Result<(), String> {
    let directory = std::path::absolute(directory).map_err(|error| said(directory, &error))?;
    let mut keys = vec![key(&directory)];
    // Claude Code may know the folder by where a link leads.
    if let Ok(real) = fs::canonicalize(&directory) {
        keys.push(key(&real));
        keys.dedup();
    }
    let file = claude.config_file(environment, &directory);
    if fs::symlink_metadata(&file).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return create(&file, &keys);
    }
    // Looked at before the lock, so that nothing is waited for when there is nothing to do.
    if changed(&file, &keys)?.is_none() {
        return Ok(());
    }
    let _lock = Lock::take(&file)?;
    // Again, as it is under the lock.
    let Some((target, mode, text)) = changed(&file, &keys)? else {
        return Ok(());
    };
    let staged = Staged::write(&target, mode, &text)?;
    fs::rename(&staged.0, &target).map_err(|error| said(&target, &error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, ClaudeHome) {
        let root =
            std::env::temp_dir().join(format!("orcxide-trust-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).expect("directory");
        fs::create_dir_all(root.join("work")).expect("directory");
        let claude = ClaudeHome {
            home: root.join("home"),
            config_directory: None,
            custom_oauth: false,
        };
        (root, claude)
    }

    fn read(file: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(file).expect("read")).expect("JSON")
    }

    #[test]
    fn only_the_trust_of_the_folder_is_added_and_the_link_and_the_mode_stay() {
        let (root, claude) = scratch("keeps");
        let (real, file) = (root.join("real.json"), root.join("home/.claude.json"));
        let work = root.join("work");
        let before = format!(
            "{{\"z\":1,\"oauthAccount\":{{\"id\":\"a\"}},\"projects\":{{\"/other\":{{\"x\":[1.5]}},\"{}\":{{\"y\":2}}}},\"a\":null}}",
            work.display()
        );
        fs::write(&real, &before).expect("write");
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).expect("mode");
        std::os::unix::fs::symlink(&real, &file).expect("link");
        trust(&claude, &[], &work).expect("trusted");
        let mut expected: Value = serde_json::from_str(&before).expect("JSON");
        expected["projects"][&key(&work)][ACCEPTED] = true.into();
        assert_eq!(read(&file), expected);
        let order: Vec<String> = read(&file)
            .as_object()
            .expect("object")
            .keys()
            .cloned()
            .collect();
        assert_eq!(order, ["z", "oauthAccount", "projects", "a"]);
        assert!(fs::symlink_metadata(&file).expect("link").is_symlink());
        assert_eq!(
            fs::metadata(&real).expect("real").permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(fs::read_dir(&root).expect("root").count(), 3);
        // Nothing is written when there is nothing to change.
        let written = fs::read(&real).expect("read");
        trust(&claude, &[], &work).expect("again");
        assert_eq!(fs::read(&real).expect("read"), written);
        fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn a_configuration_is_made_for_an_account_unless_it_is_to_be_restored() {
        let (root, claude) = scratch("makes");
        let (account, work) = (root.join("account"), root.join("work"));
        let environment = [(CONFIG_DIRECTORY.to_owned(), account.display().to_string())];
        // Its folder is not made.
        trust(&claude, &environment, &work).expect("nothing");
        assert!(!account.exists());
        fs::create_dir_all(account.join("backups")).expect("directory");
        fs::write(account.join("backups/.claude.json.backup.1"), "{}").expect("write");
        trust(&claude, &environment, &work).expect("nothing");
        assert!(!account.join(".claude.json").exists());
        fs::remove_dir_all(account.join("backups")).expect("remove");
        trust(&claude, &environment, &work).expect("made");
        let file = account.join(".claude.json");
        assert_eq!(read(&file)["projects"][key(&work)][ACCEPTED], true);
        assert_eq!(
            fs::metadata(&file).expect("file").permissions().mode() & 0o777,
            0o600
        );
        assert!(!root.join("home/.claude.json").exists());
        fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn only_a_workspace_of_a_project_that_wants_it_is_trusted() {
        let (root, claude) = scratch("projects");
        let (checkout, linked) = (root.join("work"), root.join("linked"));
        fs::create_dir_all(checkout.join(".git/worktrees/linked")).expect("directory");
        fs::create_dir_all(&linked).expect("directory");
        let gitdir = checkout.join(".git/worktrees/linked");
        fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .expect("write");
        let file = root.join("home/.claude.json");
        let mut project = Repository {
            path: checkout,
            name: "work".to_owned(),
            folder: false,
            settings: orcxide_core::RepositorySettings::default(),
        };
        before_start(&claude, [&project], &[], &root.join("home")).expect("nothing");
        project.settings.agents_ask = true;
        before_start(&claude, [&project], &[], &linked).expect("nothing");
        assert!(!file.exists());
        project.settings.agents_ask = false;
        before_start(&claude, [&project], &[], &linked).expect("trusted");
        assert_eq!(read(&file)["projects"][key(&linked)][ACCEPTED], true);
        fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn what_cannot_be_read_and_what_is_locked_is_left() {
        let (root, claude) = scratch("leaves");
        let (file, work) = (root.join("home/.claude.json"), root.join("work"));
        for broken in ["{ broken", "[]", r#"{"projects":3}"#] {
            fs::write(&file, broken).expect("write");
            assert!(trust(&claude, &[], &work).is_err());
            assert_eq!(fs::read_to_string(&file).expect("read"), broken);
        }
        fs::write(&file, "{}").expect("write");
        fs::create_dir(root.join("home/.claude.json.lock")).expect("lock");
        assert!(trust(&claude, &[], &work).is_err());
        assert_eq!(fs::read_to_string(&file).expect("read"), "{}");
        fs::remove_dir_all(&root).expect("remove");
    }
}
