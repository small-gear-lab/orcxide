// The files of Google follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-credential-store.ts
//   src/shared/google/google-bot-accounts.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is kept of Google on this computer: the OAuth client of the owner, each account signed in with it, the default
//! account and the bots that may use them. Secrets and tokens are in the keyring only; the files, which only the owner
//! reads, hold what they are known by.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use orcxide_core::SecretTools;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::readiness::Readiness;
use super::scopes::Choice;

/// What names an account: one address, however it was written.
pub fn key(email: &str) -> String {
    email.trim().to_lowercase()
}

/// The client of a "Desktop app", which new sign-ins use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub id: String,
    pub secret: String,
    pub project_id: Option<String>,
    /// In milliseconds since 1970.
    pub saved_at: i64,
}

#[derive(Serialize, Deserialize)]
struct ClientFile {
    client_id: String,
    project_id: Option<String>,
    saved_at: i64,
}

/// Why Google ended a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub reason: String,
    /// Google's own words.
    pub google: Option<String>,
}

/// One account, without its secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
    /// Google's stable id for the account.
    pub sub: String,
    /// The client its grant belongs to: a refresh must use it.
    pub client_id: String,
    pub project_id: Option<String>,
    pub granted: Vec<String>,
    /// What was picked at sign-in.
    pub choices: Vec<Choice>,
    /// Set once Google ended the grant; the account stays listed to be signed in again.
    pub ended: Option<Ended>,
    pub services: Vec<Readiness>,
    pub checked_at: Option<i64>,
    pub connected_at: i64,
    /// Until when the access token works.
    pub expires_at: i64,
}

/// The secrets of an account, as the keyring holds them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Tokens {
    pub client_secret: String,
    pub refresh_token: Option<String>,
    pub access_token: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    accounts: Vec<Account>,
    default: Option<String>,
}

/// Which accounts a bot may use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    /// Every account, now and later, without a list.
    pub accounts: Option<Vec<String>>,
}

impl Access {
    pub fn may_use(&self, email: &str) -> bool {
        let listed = |all: &Vec<String>| all.iter().any(|one| key(one) == key(email));
        self.accounts.as_ref().is_none_or(listed)
    }

    /// The account that a bot's calls without `--account` use: the default of the computer when the bot may use it,
    /// else the first account chosen for it.
    pub fn default_among(&self, computer: Option<&str>) -> Option<String> {
        match computer {
            Some(email) if self.may_use(email) => Some(key(email)),
            _ => self.accounts.as_ref()?.first().map(|one| key(one)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    secrets: SecretTools,
}

fn said(path: &Path) -> impl FnOnce(std::io::Error) -> String + '_ {
    move |error| format!("{}: {error}", path.display())
}

impl Store {
    pub const fn new(dir: PathBuf, secrets: SecretTools) -> Self {
        Self { dir, secrets }
    }

    fn folder(&self) -> Result<(), String> {
        let mut made = fs::DirBuilder::new();
        made.recursive(true).mode(0o700);
        made.create(&self.dir).map_err(said(&self.dir))
    }

    /// Run `change` while no other program changes these files.
    pub(super) fn locked<T>(
        &self,
        change: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.folder()?;
        let path = self.dir.join("lock");
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(said(&path))?;
        file.lock().map_err(said(&path))?;
        change()
    }

    pub(super) fn read<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T, String> {
        let path = self.dir.join(name);
        match fs::read_to_string(&path) {
            // A damaged file is said, never taken for none and written over.
            Ok(text) => serde_json::from_str(&text)
                .map_err(|error| format!("{}: the saved file is damaged: {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(error) => Err(said(&path)(error)),
        }
    }

    pub(super) fn write<T: Serialize>(&self, name: &str, value: &T) -> Result<(), String> {
        let path = self.dir.join(name);
        let written = self.dir.join(format!("{name}.new"));
        let text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
        let mut file = File::options()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&written)
            .map_err(said(&written))?;
        file.write_all(text.as_bytes()).map_err(said(&written))?;
        fs::rename(&written, &path).map_err(said(&path))
    }

    /// What the entries of the keyring are under, so that two data folders keep theirs apart.
    fn attributes<'a>(&'a self, name: &'a str) -> [(&'static str, &'a OsStr); 3] {
        [
            ("service", OsStr::new("orcxide-google")),
            ("store", self.dir.as_os_str()),
            ("name", OsStr::new(name)),
        ]
    }

    fn keep(&self, name: &str, value: &str) -> Result<(), String> {
        self.secrets
            .store_entry("orcxide Google sign-in", &self.attributes(name), value)
    }

    pub fn client(&self) -> Result<Option<Client>, String> {
        let file: Option<ClientFile> = self.read("client.json")?;
        let Some(file) = file else {
            return Ok(None);
        };
        // One whose secret cannot be had is none: it is imported again.
        let secret = self.secrets.lookup_entry(&self.attributes("client"));
        Ok(secret.ok().map(|secret| Client {
            id: file.client_id,
            secret,
            project_id: file.project_id,
            saved_at: file.saved_at,
        }))
    }

    pub fn save_client(&self, client: &Client) -> Result<(), String> {
        self.locked(|| {
            self.keep("client", &client.secret)?;
            let file = ClientFile {
                client_id: client.id.clone(),
                project_id: client.project_id.clone(),
                saved_at: client.saved_at,
            };
            self.write("client.json", &Some(file))
        })
    }

    /// The accounts, the one that was signed in first at the start.
    pub fn accounts(&self) -> Result<Vec<Account>, String> {
        let mut accounts = self.read::<Index>("accounts.json")?.accounts;
        accounts.sort_by_key(|account| account.connected_at);
        Ok(accounts)
    }

    pub fn account(&self, email: &str) -> Result<Option<Account>, String> {
        let mut all = self.accounts()?.into_iter();
        Ok(all.find(|account| key(&account.email) == key(email)))
    }

    pub fn tokens(&self, email: &str) -> Result<Tokens, String> {
        let name = format!("account:{}", key(email));
        let kept = self.secrets.lookup_entry(&self.attributes(&name))?;
        serde_json::from_str(&kept).map_err(|error| error.to_string())
    }

    fn put(&self, account: &Account, tokens: &Tokens) -> Result<(), String> {
        let name = format!("account:{}", key(&account.email));
        let kept = serde_json::to_string(tokens).map_err(|error| error.to_string())?;
        self.keep(&name, &kept)?;
        let mut index: Index = self.read("accounts.json")?;
        index
            .accounts
            .retain(|one| key(&one.email) != key(&account.email));
        index.accounts.push(account.clone());
        self.write("accounts.json", &index)
    }

    /// Keep an account and its tokens.
    pub fn save(&self, account: &Account, tokens: &Tokens) -> Result<(), String> {
        self.locked(|| self.put(account, tokens))
    }

    /// As [`Self::save`], only while the grant is still the one of `refresh_token`: a sign-in that was made since, or
    /// a disconnect, is not undone by what was renewed or checked before it.
    pub fn replace(
        &self,
        account: &Account,
        tokens: &Tokens,
        refresh_token: &str,
    ) -> Result<(), String> {
        self.locked(|| {
            let listed = self.account(&account.email)?.is_some();
            let now = self.tokens(&account.email).ok();
            if listed && now.and_then(|t| t.refresh_token).as_deref() == Some(refresh_token) {
                self.put(account, tokens)?;
            }
            Ok(())
        })
    }

    pub fn remove(&self, email: &str) -> Result<(), String> {
        self.locked(|| {
            let name = format!("account:{}", key(email));
            self.secrets.clear_entry(&self.attributes(&name))?;
            let mut index: Index = self.read("accounts.json")?;
            index.accounts.retain(|one| key(&one.email) != key(email));
            self.write("accounts.json", &index)
        })
    }

    /// The account that calls and rules without `--account` use. Without a saved pick, or with one that is gone, it is
    /// the oldest, which is then kept: a later sign-in never moves it.
    pub fn default_account(&self) -> Result<Option<String>, String> {
        self.locked(|| {
            let mut index: Index = self.read("accounts.json")?;
            index.accounts.sort_by_key(|account| account.connected_at);
            let saved = index.default.as_deref().map(key);
            let picked = index
                .accounts
                .iter()
                .find(|one| Some(key(&one.email)) == saved)
                .or_else(|| index.accounts.first())
                .map(|one| one.email.clone());
            if picked.is_some() && picked.as_deref().map(key) != saved {
                index.default.clone_from(&picked);
                self.write("accounts.json", &index)?;
            }
            Ok(picked)
        })
    }

    pub fn set_default(&self, email: &str) -> Result<String, String> {
        self.locked(|| {
            let mut index: Index = self.read("accounts.json")?;
            let picked = index
                .accounts
                .iter()
                .find(|one| key(&one.email) == key(email))
                .map(|one| one.email.clone())
                .ok_or_else(|| format!("{email} isn't connected on this computer."))?;
            index.default = Some(picked.clone());
            self.write("accounts.json", &index)?;
            Ok(picked)
        })
    }

    /// The bots that may use Google, by the folder of each.
    pub fn bots(&self) -> Result<BTreeMap<String, Access>, String> {
        self.read("bots.json")
    }

    /// Turn a bot's use of Google on, with `access`, or off.
    pub fn set_bot(&self, folder: &str, access: Option<Access>) -> Result<(), String> {
        self.locked(|| {
            let mut bots = self.bots()?;
            match access {
                Some(access) => bots.insert(folder.to_owned(), access),
                None => bots.remove(folder),
            };
            self.write("bots.json", &bots)
        })
    }
}
