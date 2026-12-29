//! The keys and cookies of the providers of usage that are entered in the settings. They are kept in the keyring of
//! the desktop only; a file beside the registry of projects names those that are there, so that the keyring is asked
//! for nothing else. Without a keyring nothing is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use orcxide_core::{Places, SecretTools};

use crate::i18n::tr;

/// One value that is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Secret {
    DeepSeek,
    MiniMaxKey,
    MiniMaxCookie,
    OpenCodeGoKey,
    OpenCodeGoCookie,
    ZCode,
}

impl Secret {
    pub(crate) const ALL: [Self; 6] = [
        Self::DeepSeek,
        Self::MiniMaxKey,
        Self::MiniMaxCookie,
        Self::OpenCodeGoKey,
        Self::OpenCodeGoCookie,
        Self::ZCode,
    ];

    /// The name of its row in the settings.
    pub(crate) const fn setting(self) -> &'static str {
        match self {
            Self::DeepSeek => "usage_accounts.deepseek_api_key",
            Self::MiniMaxKey => "usage_accounts.minimax_api_key",
            Self::MiniMaxCookie => "usage_accounts.minimax_cookie",
            Self::OpenCodeGoKey => "usage_accounts.opencode_go_api_key",
            Self::OpenCodeGoCookie => "usage_accounts.opencode_go_cookie",
            Self::ZCode => "usage_accounts.zcode_api_key",
        }
    }

    pub(crate) fn of_setting(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.setting() == key)
    }

    /// What the keyring files it under.
    const fn name(self) -> &'static str {
        match self {
            Self::DeepSeek => "deepseek-api-key",
            Self::MiniMaxKey => "minimax-api-key",
            Self::MiniMaxCookie => "minimax-cookie",
            Self::OpenCodeGoKey => "opencode-go-api-key",
            Self::OpenCodeGoCookie => "opencode-go-cookie",
            Self::ZCode => "zcode-api-key",
        }
    }

    pub(crate) const fn is_cookie(self) -> bool {
        matches!(self, Self::MiniMaxCookie | Self::OpenCodeGoCookie)
    }

    /// What is said in its empty field.
    pub(crate) fn placeholder(self) -> &'static str {
        match self {
            Self::DeepSeek => tr("Paste your DeepSeek API key (sk-...)"),
            Self::MiniMaxKey => tr("Paste your MiniMax API key"),
            Self::MiniMaxCookie => "_token=...",
            Self::OpenCodeGoKey => "sk-...",
            Self::OpenCodeGoCookie => "__Host-console_session=...",
            Self::ZCode => tr("Paste your GLM Coding Plan API key"),
        }
    }

    /// What is said when it could not be kept or removed, in the words of Orca.
    pub(crate) fn not_saved(self) -> &'static str {
        match self {
            Self::DeepSeek => tr("DeepSeek API key update failed."),
            Self::MiniMaxKey => tr("MiniMax API key was not saved."),
            Self::MiniMaxCookie => tr("MiniMax cookie was not saved."),
            Self::OpenCodeGoKey | Self::OpenCodeGoCookie => {
                tr("OpenCode Go credential update failed.")
            }
            Self::ZCode => tr("GLM Coding Plan credential update failed."),
        }
    }
}

/// The values. It is not `Debug`, so that they are never written to a log.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secrets(BTreeMap<Secret, String>);

impl Secrets {
    /// Empty when nothing is kept.
    pub(crate) fn get(&self, secret: Secret) -> &str {
        self.0.get(&secret).map_or("", String::as_str)
    }
}

/// What was found in the keyring.
#[derive(Default)]
pub struct Read {
    /// Those that the file names.
    pub(crate) kept: BTreeSet<Secret>,
    pub(crate) values: Secrets,
    /// Why one that is kept could not be read.
    pub(crate) problems: BTreeMap<Secret, String>,
}

/// The file beside the registry of projects.
pub fn file_of_user() -> Option<PathBuf> {
    Some(
        Places::of_user()?
            .registry
            .with_file_name("usage-keys.json"),
    )
}

/// One thing at a time changes the file and the keyring.
static CHANGING: Mutex<()> = Mutex::new(());

fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn listed(file: &Path) -> BTreeSet<Secret> {
    let names: Vec<String> = std::fs::read(file)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    Secret::ALL
        .into_iter()
        .filter(|s| names.iter().any(|name| name == s.name()))
        .collect()
}

fn list(file: &Path, kept: &BTreeSet<Secret>) -> Result<(), String> {
    let names: Vec<&str> = kept.iter().map(|s| s.name()).collect();
    let text = serde_json::to_string(&names).map_err(|error| error.to_string())?;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    std::fs::write(file, text).map_err(|error| error.to_string())
}

/// The file is part of it, so that two data folders keep theirs apart.
fn attributes(file: &Path, secret: Secret) -> [(&'static str, &OsStr); 2] {
    [
        ("usage", file.as_os_str()),
        ("secret", OsStr::new(secret.name())),
    ]
}

pub fn read(file: &Path, tools: &SecretTools) -> Read {
    let _alone = changing();
    let mut read = Read {
        kept: listed(file),
        ..Read::default()
    };
    for &secret in &read.kept {
        match tools.lookup_entry(&attributes(file, secret)) {
            Ok(value) => {
                read.values.0.insert(secret, value);
            }
            Err(error) => {
                read.problems.insert(secret, error);
            }
        }
    }
    read
}

/// Keep a value, and see that it comes back as it went in.
pub fn keep(file: &Path, tools: &SecretTools, secret: Secret, value: &str) -> Result<(), String> {
    let _alone = changing();
    let attributes = attributes(file, secret);
    let label = format!("orcxide {}", secret.name());
    tools.store_entry(&label, &attributes, value)?;
    if tools.lookup_entry(&attributes)? != value {
        return Err(tr("the keyring did not give back what it was given").to_owned());
    }
    let mut kept = listed(file);
    kept.insert(secret);
    list(file, &kept)
}

/// Remove a value. When the keyring cannot be asked to let go of it, it stays named.
pub fn forget(file: &Path, tools: &SecretTools, secret: Secret) -> Result<(), String> {
    let _alone = changing();
    tools.clear_entry(&attributes(file, secret))?;
    let mut kept = listed(file);
    kept.remove(&secret);
    list(file, &kept)
}

#[cfg(test)]
mod tests {
    use super::{Secret, forget, keep, read};

    #[test]
    fn a_key_is_kept_read_and_forgotten_in_the_keyring_only() {
        let root = std::env::temp_dir().join(format!("orcxide-usage-keys-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("usage-keys.json");
        let mut tools = crate::bot_tool_oauth::tests::keyring(&root);

        keep(&file, &tools, Secret::ZCode, "made-up-value").expect("kept");
        let found = read(&file, &tools);
        assert_eq!(found.values.get(Secret::ZCode), "made-up-value");
        assert!(found.problems.is_empty());
        let named = std::fs::read_to_string(&file).expect("names");
        assert_eq!(named, r#"["zcode-api-key"]"#);

        // A keyring that cannot be asked is said, and what is kept stays named.
        let stand_in = std::mem::replace(&mut tools.secret_tool, root.join("nothing"));
        let found = read(&file, &tools);
        assert!(found.problems.contains_key(&Secret::ZCode));
        assert_eq!(found.values.get(Secret::ZCode), "");
        assert!(forget(&file, &tools, Secret::ZCode).is_err());
        assert!(keep(&file, &tools, Secret::DeepSeek, "other").is_err());
        assert_eq!(std::fs::read_to_string(&file).expect("names"), named);

        tools.secret_tool = stand_in;
        forget(&file, &tools, Secret::ZCode).expect("forgotten");
        assert!(read(&file, &tools).kept.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
