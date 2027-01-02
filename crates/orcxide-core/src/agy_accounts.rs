//! The accounts of Antigravity: `agy` has one sign-in, in the keyring of the desktop or in a file of its own, and a
//! switch puts another saved one there.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit f1b33602821c,
//! `src/main/antigravity/accounts/native-account-{service,match,state}.ts` and
//! `src/main/antigravity/credentials/native-{credential-codec,credential-slot,linux-credentials,linux-file-fallback}.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.
//!
//! The saved sign-ins are in the keyring too. The file of orcxide names them and holds no secret.

use std::ffi::OsStr;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::SecretTools;
use crate::words::said;

/// `secret-tool` cuts a longer input short without a word.
const MOST_BYTES: usize = 8191;

/// A sign-in as `agy` keeps it.
#[derive(Debug, Clone)]
struct Credential {
    contents: String,
    method: String,
    subject: Option<String>,
    email: Option<String>,
    refresh: Option<String>,
    /// Of `agy` 1.5.30 and later, kept beside the older one.
    unified: bool,
}

fn parse(contents: &str) -> Result<Credential, String> {
    let bad = || said("Antigravity credentials could not be decoded.", &[]);
    let value: Value = serde_json::from_str(contents).map_err(|_| bad())?;
    let legacy = value.get("token").is_none()
        && value.get("auth_method").is_none()
        && value["unified"] != true;
    let token = if legacy { &value } else { &value["token"] };
    if token["access_token"]
        .as_str()
        .is_none_or(|t| t.trim().is_empty())
    {
        return Err(bad());
    }
    let id_token = value["id_token"]
        .as_str()
        .or_else(|| token["id_token"].as_str());
    // Claims that nothing verifies: they name the account and allow nothing.
    let claims = id_token.and_then(|jwt| {
        let part = jwt.split('.').nth(1)?;
        let bytes = URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok()?;
        let claims: Value = serde_json::from_slice(&bytes).ok()?;
        let google = ["accounts.google.com", "https://accounts.google.com"];
        google.contains(&claims["iss"].as_str()?).then_some(claims)
    });
    let claim = |name: &str| {
        let text = claims.as_ref()?.get(name)?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let verified = claims.as_ref().is_some_and(|c| c["email_verified"] == true);
    let written = [&value["id_token_email"], &token["id_token_email"]];
    let written = written.iter().find_map(|v| v.as_str()).map(str::trim);
    Ok(Credential {
        contents: contents.to_owned(),
        method: value["auth_method"].as_str().unwrap_or_default().to_owned(),
        subject: claim("sub"),
        email: claim("email")
            .filter(|_| verified)
            .or_else(|| written.filter(|e| e.contains('@')).map(str::to_owned)),
        refresh: token["refresh_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(str::to_owned),
        unified: value["unified"] == true,
    })
}

/// What `go-keyring` puts before a value that it encoded.
fn decode(value: &str) -> String {
    let value = value.trim();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).ok();
    if let Some(encoded) = value.strip_prefix("go-keyring-base64:")
        && let Some(found) = STANDARD.decode(encoded).ok().and_then(text)
    {
        return found;
    }
    if let Some(encoded) = value.strip_prefix("go-keyring-encoded:") {
        let pairs = (0..encoded.len()).step_by(2);
        let bytes: Option<Vec<u8>> = pairs
            .map(|at| u8::from_str_radix(encoded.get(at..at + 2)?, 16).ok())
            .collect();
        return bytes.and_then(text).unwrap_or_else(|| value.to_owned());
    }
    value.to_owned()
}

/// A saved account, as the file of orcxide names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyAccount {
    pub id: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub method: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Vault {
    #[serde(default)]
    accounts: Vec<AgyAccount>,
    /// Hashes of the sign-ins of removed accounts, so that a switch does not save one again.
    #[serde(default)]
    removed: Vec<String>,
}

/// The saved accounts and the one `agy` is signed in to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgyState {
    pub accounts: Vec<AgyAccount>,
    pub active: Option<String>,
    /// Whether `agy` is signed in at all, and with which address.
    pub signed_in: Option<Option<String>>,
}

#[derive(Debug, Clone)]
pub struct Agy {
    pub home: PathBuf,
    /// The file that names the saved accounts.
    pub vault: PathBuf,
    pub tools: SecretTools,
    /// `AGY_UNIFIED_LOGIN` does not turn the unified sign-in off.
    pub unified_allowed: bool,
    /// `agy` keeps its sign-in in its file: there is no keyring to reach, as over SSH.
    pub file_store: bool,
}

impl Agy {
    /// The one of the user, with what its environment says.
    #[must_use]
    pub fn of_user(tools: SecretTools) -> Option<Self> {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let home = PathBuf::from(set("HOME")?);
        let data = set("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
        let unified = std::env::var("AGY_UNIFIED_LOGIN").unwrap_or_default();
        let forced = set("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
        let remote = ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY", "WSL_DISTRO_NAME"]
            .iter()
            .any(|name| set(name).is_some());
        let bus = set("DBUS_SESSION_BUS_ADDRESS").is_some()
            || set("XDG_RUNTIME_DIR").is_some_and(|dir| Path::new(&dir).join("bus").exists());
        Some(Self {
            vault: data.join("orcxide/antigravity-accounts.json"),
            home,
            tools,
            unified_allowed: ["", "1", "true", "on"]
                .contains(&unified.trim().to_lowercase().as_str()),
            file_store: forced || remote || !bus,
        })
    }

    fn folder(&self) -> PathBuf {
        self.home.join(".gemini/antigravity-cli")
    }

    fn file(&self, unified: bool) -> PathBuf {
        let name = if unified {
            "antigravity-oauth-token-unified"
        } else {
            "antigravity-oauth-token"
        };
        self.folder().join(name)
    }

    /// The flag by which `agy` reads the unified sign-in: beside the files when it keeps files.
    fn flag(&self, in_files: bool) -> PathBuf {
        if in_files {
            self.folder()
                .join("antigravity-oauth-token-unified-session")
        } else {
            self.home.join(".gemini/antigravity-unified-session")
        }
    }

    /// The flag that says which sign-in `agy` reads now.
    fn active_flag(&self) -> Result<PathBuf, String> {
        let flag = self.flag(self.file_store);
        // Without its keyring item `agy` goes by its files.
        let fallback = self.flag(true);
        if !self.file_store
            && !flag.exists()
            && fallback.exists()
            && self.file(true).is_file()
            && self.keyring_read(false)?.is_none()
        {
            return Ok(fallback);
        }
        Ok(flag)
    }

    const fn slot_account(unified: bool) -> &'static str {
        if unified {
            "antigravity-unified"
        } else {
            "antigravity"
        }
    }

    fn missing_tool() -> String {
        said(
            "Antigravity account switching on Linux needs secret-tool. Install libsecret-tools (or your distribution’s equivalent) and try again.",
            &[],
        )
    }

    fn keyring(&self, arguments: &[&str], input: Option<&str>) -> Result<Option<String>, String> {
        let arguments = arguments.iter().map(OsStr::new);
        match self.tools.secret_tool_says(arguments, input) {
            Ok(value) => Ok(Some(value)),
            // It ends without a word when there is nothing under the attributes.
            Err(words) if words.is_empty() => Ok(None),
            Err(_) if !self.has_tool() => Err(Self::missing_tool()),
            // What it says may hold the value.
            Err(_) => Err(said(
                "The Antigravity Linux keyring could not be accessed.",
                &[],
            )),
        }
    }

    fn has_tool(&self) -> bool {
        let tool = &self.tools.secret_tool;
        tool.is_file()
            || std::env::var_os("PATH")
                .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(tool).is_file()))
    }

    /// The sign-in that the keyring holds for `agy`.
    fn keyring_read(&self, unified: bool) -> Result<Option<String>, String> {
        if self.file_store {
            return Ok(None);
        }
        let account = Self::slot_account(unified);
        let found = self.keyring(&["lookup", "service", "gemini", "username", account], None)?;
        Ok(found.filter(|v| !v.is_empty()).map(|v| decode(&v)))
    }

    /// The sign-in that `agy` reads now.
    fn current(&self) -> Result<Option<Credential>, String> {
        let unified = self.unified_allowed && self.active_flag()?.exists();
        let stored = match self.keyring_read(unified) {
            Ok(stored) => stored,
            // Without the tool the file may still tell.
            Err(error) if error == Self::missing_tool() && self.file(unified).is_file() => None,
            Err(error) => return Err(error),
        };
        let contents = stored.or_else(|| fs::read_to_string(self.file(unified)).ok());
        contents.map(|contents| parse(&contents)).transpose()
    }

    /// The files that a copy of the sign-in of `agy` is made of, for a home of its own: none of them where `agy`
    /// keeps it in the keyring, which every home shares, and nothing at all where no sign-in can be had without
    /// asking the owner to unlock something.
    ///
    /// # Errors
    ///
    /// When the keyring cannot be read.
    pub fn naming_login(&self) -> Result<Option<Vec<PathBuf>>, String> {
        // After a keyring that did not answer, `agy` may read either store, and a new home would not know.
        if self
            .folder()
            .join("cache/antigravity-keyring-unavailable")
            .exists()
        {
            return Ok(None);
        }
        let unified = self.unified_allowed && self.active_flag()?.exists();
        if self.keyring_read(unified)?.is_some() {
            return Ok(Some(Vec::new()));
        }
        let token = self.file(unified);
        let whole = fs::read(&token)
            .is_ok_and(|read| serde_json::from_slice::<serde::de::IgnoredAny>(&read).is_ok());
        let mut files = vec![token];
        if unified {
            files.push(self.flag(true));
        }
        Ok(whole.then_some(files))
    }

    /// Put `wanted` where `agy` reads it, while it still reads `expected`.
    fn write(&self, wanted: &Credential, expected: Option<&Credential>) -> Result<(), String> {
        let changed = || {
            said(
                "The native Antigravity credential changed during selection; refresh before retrying.",
                &[],
            )
        };
        if self
            .folder()
            .join("cache/antigravity-keyring-unavailable")
            .exists()
        {
            return Err(said(
                "Antigravity has a keyring fallback marker, so which store it will use cannot be told.",
                &[],
            ));
        }
        if wanted.unified && !self.unified_allowed {
            return Err(said(
                "This Antigravity account uses unified sign-in, which AGY_UNIFIED_LOGIN turns off for agy here.",
                &[],
            ));
        }
        let flag = self.active_flag()?;
        let source = self.unified_allowed && flag.exists();
        let target = wanted.unified;
        let now = self.current()?;
        if now.as_ref().map(|c| &c.contents) != expected.map(|c| &c.contents) {
            return Err(changed());
        }
        // A stale item of the keyring would be read before a new file.
        let in_keyring =
            self.keyring_read(source)?.is_some() || self.keyring_read(target)?.is_some();
        if in_keyring {
            if wanted.contents.len() > MOST_BYTES {
                return Err(said(
                    "Antigravity credentials exceed the keyring limit.",
                    &[],
                ));
            }
            let account = Self::slot_account(target);
            let label = format!("--label=Password for '{account}' on 'gemini'");
            let store = ["store", &label, "service", "gemini", "username", account];
            self.keyring(&store, Some(&wanted.contents))?;
        } else {
            write_private(&self.file(target), &wanted.contents)?;
        }
        if source != target {
            if target {
                write_private(&flag, "")?;
            } else {
                for flag in [flag, self.flag(true)] {
                    let gone = fs::remove_file(flag);
                    if gone.is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound) {
                        return Err(changed());
                    }
                }
            }
        }
        if self
            .current()?
            .is_none_or(|c| c.contents != wanted.contents)
        {
            return Err(changed());
        }
        Ok(())
    }

    fn load(&self) -> Result<Vault, String> {
        match fs::read_to_string(&self.vault) {
            Ok(text) => serde_json::from_str(&text).map_err(|_| save_failed()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vault::default()),
            Err(_) => Err(save_failed()),
        }
    }

    fn keep(&self, vault: &Vault) -> Result<(), String> {
        let text = serde_json::to_string_pretty(vault).map_err(|_| save_failed())?;
        write_private(&self.vault, &text)
    }

    fn saved(&self, id: &str) -> Result<Credential, String> {
        let attributes = [("antigravity-account", OsStr::new(id))];
        parse(&self.tools.lookup_entry(&attributes)?)
    }

    fn save(&self, id: &str, credential: &Credential) -> Result<(), String> {
        let attributes = [("antigravity-account", OsStr::new(id))];
        let label = "orcxide Antigravity account";
        self.tools
            .store_entry(label, &attributes, &credential.contents)
    }

    /// The saved account that `current` is the sign-in of.
    fn matching(&self, vault: &Vault, current: &Credential) -> Option<String> {
        let mut same = vault.accounts.iter().filter(|a| {
            match (&a.subject, &current.subject) {
                (Some(a_subject), Some(subject)) => {
                    a_subject == subject && a.method == current.method
                }
                // A refresh of `agy` drops who it is and keeps the token that renews it.
                _ => self.saved(&a.id).is_ok_and(|saved| {
                    saved.contents == current.contents
                        || saved.method == current.method
                            && saved.refresh.is_some()
                            && saved.refresh == current.refresh
                }),
            }
        });
        let found = same.next();
        if let Some(found) = found {
            return same.next().is_none().then(|| found.id.clone());
        }
        let email = current.email.as_ref()?;
        let mut same = vault.accounts.iter().filter(|a| {
            (a.subject.is_none() || current.subject.is_none())
                && a.method == current.method
                && a.email
                    .as_ref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(email))
        });
        let found = same.next()?;
        same.next().is_none().then(|| found.id.clone())
    }

    /// Keep what `current` is now, under the account it belongs to or a new one.
    fn remember(&self, vault: &mut Vault, current: &Credential) -> Result<String, String> {
        let found = self.matching(vault, current);
        let id = found.clone().unwrap_or_else(|| {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            let nanos = since.unwrap_or(Duration::ZERO).as_nanos();
            format!("{nanos:x}")
        });
        if found.is_none()
            || self
                .saved(&id)
                .map_or(true, |s| s.contents != current.contents)
        {
            self.save(&id, current)?;
        }
        if let Some(account) = vault.accounts.iter_mut().find(|a| a.id == id) {
            account.subject = current.subject.clone().or_else(|| account.subject.take());
            account.email = current.email.clone().or_else(|| account.email.take());
        } else {
            vault.accounts.push(AgyAccount {
                id: id.clone(),
                email: current.email.clone(),
                subject: current.subject.clone(),
                method: current.method.clone(),
            });
        }
        self.keep(vault)?;
        Ok(id)
    }

    fn state_of(&self, vault: Vault, current: Option<&Credential>) -> AgyState {
        AgyState {
            active: current.and_then(|c| self.matching(&vault, c)),
            signed_in: current.map(|c| c.email.clone()),
            accounts: vault.accounts,
        }
    }

    /// The saved accounts, with what `agy` has of the one in use kept up to date.
    ///
    /// # Errors
    ///
    /// When the sign-in of `agy` or the saved accounts cannot be read.
    pub fn state(&self) -> Result<AgyState, String> {
        let mut vault = self.load()?;
        let current = self.current()?;
        if let Some(current) = &current
            && self.matching(&vault, current).is_some()
        {
            self.remember(&mut vault, current)?;
        }
        Ok(self.state_of(vault, current.as_ref()))
    }

    /// Save the account that `agy` is signed in to.
    ///
    /// # Errors
    ///
    /// When `agy` is not signed in, or the sign-in cannot be kept.
    pub fn save_current(&self) -> Result<AgyState, String> {
        let mut vault = self.load()?;
        let current = self
            .current()?
            .ok_or_else(|| said("Sign in with agy, then save the current account.", &[]))?;
        vault.removed.retain(|hash| *hash != grant(&current));
        self.remember(&mut vault, &current)?;
        Ok(self.state_of(vault, Some(&current)))
    }

    /// Sign `agy` in to the saved account `id`. The one it leaves is saved first, so that nothing is lost.
    ///
    /// # Errors
    ///
    /// When the account is not there, or the sign-in of `agy` cannot be changed.
    pub fn select(&self, id: &str) -> Result<AgyState, String> {
        let mut vault = self.load()?;
        if !vault.accounts.iter().any(|a| a.id == id) {
            return Err(not_found());
        }
        let current = self.current()?;
        if let Some(current) = &current
            && !vault.removed.contains(&grant(current))
        {
            self.remember(&mut vault, current)?;
        }
        let wanted = self.saved(id)?;
        if current
            .as_ref()
            .is_none_or(|c| c.contents != wanted.contents)
        {
            self.write(&wanted, current.as_ref())?;
        }
        Ok(self.state_of(vault, Some(&wanted)))
    }

    /// Forget a saved account. The one `agy` is signed in to stays.
    ///
    /// # Errors
    ///
    /// When it is in use, is not there, or cannot be taken out of the keyring.
    pub fn remove(&self, id: &str) -> Result<AgyState, String> {
        let mut vault = self.load()?;
        if !vault.accounts.iter().any(|a| a.id == id) {
            return Err(not_found());
        }
        let current = self.current()?;
        if current
            .as_ref()
            .and_then(|c| self.matching(&vault, c))
            .as_deref()
            == Some(id)
        {
            return Err(said(
                "Switch agy to another account before removing the one it is signed in to.",
                &[],
            ));
        }
        if let Ok(saved) = self.saved(id) {
            vault.removed.push(grant(&saved));
        }
        self.tools
            .clear_entry(&[("antigravity-account", OsStr::new(id))])?;
        vault.accounts.retain(|a| a.id != id);
        self.keep(&vault)?;
        Ok(self.state_of(vault, current.as_ref()))
    }
}

fn grant(credential: &Credential) -> String {
    let of = credential.refresh.as_ref().unwrap_or(&credential.contents);
    let hash = Sha256::digest(of.as_bytes());
    STANDARD.encode(hash)
}

fn not_found() -> String {
    said("Antigravity account was not found.", &[])
}

fn save_failed() -> String {
    said("Antigravity account snapshots could not be saved.", &[])
}

/// A file only its owner reads, put in place as a whole.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let folder = path.parent().ok_or_else(save_failed)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|_| save_failed())?;
    let staged = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&staged, path));
    written.map_err(|_| {
        let _ = fs::remove_file(&staged);
        save_failed()
    })
}

#[cfg(test)]
mod tests;
