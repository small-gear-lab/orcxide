//! The saved logins of the browser, one vault for each of its profiles. Sites and usernames are in one sealed index;
//! each password and note is sealed on its own, bound to its entry, so that one copied under another does not open.
//! A vault that cannot be read or opened is never written over.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser-passwords/browser-password-store.ts`, `browser-password-vault-file.ts`,
//! `browser-password-vaults.ts` and `browser-password-import-merge.ts`. Orca seals with the storage of Electron;
//! here it is AES-256-GCM with a key in the keyring.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};

use super::key::{Found, Keyring, LENGTH};
use super::{Entry, origin};

const FORMAT: &str = "orcxide-browser-passwords-v1";

/// Why nothing was done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// What to say of it; it is in English and translated where it is shown.
    Unavailable(&'static str),
    NotFound,
    InvalidOrigin,
    InvalidPassword,
    /// A username that is already saved for the site.
    Duplicate,
}

const UNREADABLE: &str = "Saved passwords exist but could not be read.";
const UNSEALABLE: &str = "Saved passwords exist but could not be decrypted on this device.";
const NO_ENCRYPTION: &str = "OS-backed encryption is unavailable.";
const NOT_READY: &str = "Secure storage is not ready.";
const UNSAVED: &str = "Could not save passwords.";
const UNDELETED: &str = "Could not delete saved passwords.";

#[derive(Serialize, Deserialize)]
struct Persisted {
    version: u8,
    format: String,
    index: String,
    passwords: BTreeMap<String, String>,
    #[serde(default)]
    notes: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    entries: Vec<Entry>,
    never_origins: Vec<String>,
}

#[derive(Default)]
struct State {
    index: Index,
    passwords: BTreeMap<String, String>,
    notes: BTreeMap<String, String>,
}

/// One row to import.
pub struct Row {
    pub url: String,
    pub username: String,
    pub password: String,
    pub note: String,
    /// Milliseconds since 1970, where the source says it.
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub imported: usize,
    /// Saved already with the same password.
    pub duplicates: usize,
    /// Saved with another password, which is kept.
    pub conflicts: usize,
    /// Without a web address or a password.
    pub invalid: usize,
    /// Passwords that the other browser protects from being read.
    pub undecryptable: usize,
}

fn seal(key: &LessSafeKey, plain: &[u8]) -> Option<String> {
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).ok()?;
    let mut sealed = plain.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(FORMAT),
        &mut sealed,
    )
    .ok()?;
    Some(STANDARD.encode([nonce.as_slice(), &sealed].concat()))
}

fn unseal(key: &LessSafeKey, sealed: &str) -> Option<Vec<u8>> {
    let mut bytes = STANDARD.decode(sealed).ok()?;
    let (nonce, rest) = bytes.split_at_mut_checked(NONCE_LEN)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    key.open_in_place(nonce, Aad::from(FORMAT), rest)
        .ok()
        .map(|plain| plain.to_vec())
}

/// A value and whose it is, sealed together.
fn seal_value(
    key: &LessSafeKey,
    kind: &str,
    id: &str,
    origin: &str,
    plain: &str,
) -> Option<String> {
    seal(key, &serde_json::to_vec(&[kind, id, origin, plain]).ok()?)
}

fn open_value(key: &LessSafeKey, kind: &str, entry: &Entry, sealed: &str) -> Option<String> {
    let [of, id, origin, plain]: [String; 4] =
        serde_json::from_slice(&unseal(key, sealed)?).ok()?;
    (of == kind && id == entry.id && origin == entry.origin).then_some(plain)
}

/// An id that no other entry has.
fn new_id() -> Option<String> {
    let mut bytes = [0; 16];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// The vaults, in one directory with a file for each profile of the browser.
#[derive(Clone)]
pub struct Vaults {
    /// Where the files are; nothing is saved without one.
    directory: Option<PathBuf>,
    keyring: Keyring,
    /// The key once it was read, and what keeps two changes apart.
    key: Arc<Mutex<Option<[u8; LENGTH]>>>,
}

impl Vaults {
    /// The vaults of whoever runs this, with their keyring.
    pub fn of_user() -> Self {
        // Tests must not read the keyring or the files of whoever runs them.
        let directory = orcxide_core::Places::of_user()
            .filter(|_| !cfg!(test))
            .map(|places| places.registry.with_file_name("browser-passwords"));
        Self::new(directory, Keyring::default())
    }

    pub fn new(directory: Option<PathBuf>, keyring: Keyring) -> Self {
        Self {
            directory,
            keyring,
            key: Arc::default(),
        }
    }

    fn file(&self, profile: &str) -> Result<PathBuf, Failure> {
        let directory = self
            .directory
            .as_ref()
            .ok_or(Failure::Unavailable(NOT_READY))?;
        if profile.is_empty()
            || !profile
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(Failure::Unavailable(NOT_READY));
        }
        Ok(directory.join(format!("{profile}.json")))
    }

    /// Whether any profile has a vault, which only the key that sealed it opens.
    fn any_vault(&self) -> bool {
        let listed = self.directory.as_ref().map(fs::read_dir);
        match listed {
            Some(Ok(listed)) => listed
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|end| end == "json")),
            Some(Err(error)) => error.kind() != io::ErrorKind::NotFound,
            None => false,
        }
    }

    fn key(&self, held: &mut Option<[u8; LENGTH]>) -> Result<LessSafeKey, Failure> {
        let unavailable = Failure::Unavailable(NO_ENCRYPTION);
        let key = if let Some(key) = held {
            *key
        } else {
            let key = match self.keyring.find().map_err(|()| unavailable.clone())? {
                Found::Key(key) => key,
                // A new key would not open what another one sealed.
                Found::None if self.any_vault() => {
                    return Err(Failure::Unavailable(UNSEALABLE));
                }
                Found::None => self.keyring.make().map_err(|()| unavailable.clone())?,
            };
            *held.insert(key)
        };
        UnboundKey::new(&AES_256_GCM, &key)
            .map(LessSafeKey::new)
            .map_err(|_| unavailable)
    }

    fn read(file: &Path, key: &LessSafeKey) -> Result<State, Failure> {
        let text = match fs::read(file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
            Err(_) => return Err(Failure::Unavailable(UNREADABLE)),
        };
        let unsealable = Failure::Unavailable(UNSEALABLE);
        let persisted: Persisted = serde_json::from_slice(&text).map_err(|_| unsealable.clone())?;
        if persisted.version != 1 || persisted.format != FORMAT {
            return Err(unsealable);
        }
        let index = unseal(key, &persisted.index)
            .and_then(|index| serde_json::from_slice(&index).ok())
            .ok_or(unsealable)?;
        Ok(State {
            index,
            passwords: persisted.passwords,
            notes: persisted.notes,
        })
    }

    fn write(file: &Path, key: &LessSafeKey, state: &State) -> Result<(), Failure> {
        let unsaved = |_| Failure::Unavailable(UNSAVED);
        let index = serde_json::to_vec(&state.index)
            .ok()
            .and_then(|index| seal(key, &index))
            .ok_or(Failure::Unavailable(NO_ENCRYPTION))?;
        let written = serde_json::to_vec(&Persisted {
            version: 1,
            format: FORMAT.to_owned(),
            index,
            passwords: state.passwords.clone(),
            notes: state.notes.clone(),
        })
        .map_err(|_| Failure::Unavailable(UNSAVED))?;
        let directory = file.parent().ok_or(Failure::Unavailable(UNSAVED))?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)
            .map_err(unsaved)?;
        let part = file.with_extension("part");
        let _ = fs::remove_file(&part);
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)
            .map_err(unsaved)?;
        out.write_all(&written).map_err(unsaved)?;
        out.sync_all().map_err(unsaved)?;
        fs::rename(&part, file).map_err(unsaved)
    }

    /// Run `work` on the vault of `profile`, and write it when `work` says that it changed.
    fn with<T>(
        &self,
        profile: &str,
        work: impl FnOnce(&mut State, &LessSafeKey) -> Result<(T, bool), Failure>,
    ) -> Result<T, Failure> {
        let file = self.file(profile)?;
        let mut held = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        // Nothing has been saved and nothing is about to be: the keyring is not asked.
        let key = self.key(&mut held)?;
        let mut state = Self::read(&file, &key)?;
        let (value, changed) = work(&mut state, &key)?;
        if changed {
            Self::write(&file, &key, &state)?;
        }
        drop(held);
        Ok(value)
    }

    /// Whether the profile has a vault, told without the keyring.
    pub fn has_vault(&self, profile: &str) -> bool {
        self.file(profile)
            .is_ok_and(|file| !matches!(fs::metadata(file), Err(error) if error.kind() == io::ErrorKind::NotFound))
    }

    /// The logins and the sites of "Never for this site" of a profile. Where nothing was saved, the keyring is only
    /// asked whether it answers: no key is made to look at an empty list.
    pub fn list(&self, profile: &str) -> Result<(Vec<Entry>, Vec<String>), Failure> {
        let file = self.file(profile)?;
        if !self.has_vault(profile) {
            let held = self.key.lock().unwrap_or_else(PoisonError::into_inner);
            if held.is_none() {
                self.keyring
                    .find()
                    .map_err(|()| Failure::Unavailable(NO_ENCRYPTION))?;
            }
            drop(held);
            return Ok(Default::default());
        }
        let mut held = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        let key = self.key(&mut held)?;
        let index = Self::read(&file, &key)?.index;
        drop(held);
        Ok((index.entries, index.never_origins))
    }

    fn open(&self, profile: &str, id: &str, kind: &str) -> Result<String, Failure> {
        self.with(profile, |state, key| {
            let entry = state.index.entries.iter().find(|entry| entry.id == id);
            let entry = entry.ok_or(Failure::NotFound)?;
            let held = if kind == "note" {
                &state.notes
            } else {
                &state.passwords
            };
            let value = match held.get(id) {
                Some(sealed) => {
                    open_value(key, kind, entry, sealed).ok_or(Failure::Unavailable(UNSEALABLE))?
                }
                // An entry without a note has an empty one.
                None if kind == "note" => String::new(),
                None => return Err(Failure::NotFound),
            };
            Ok((value, false))
        })
    }

    pub fn password(&self, profile: &str, id: &str) -> Result<String, Failure> {
        self.open(profile, id, "password")
    }

    pub fn note(&self, profile: &str, id: &str) -> Result<String, Failure> {
        self.open(profile, id, "note")
    }

    /// Save a login, or the password of one that has the same origin and username. Returns its id and whether it is
    /// a new one.
    pub fn add(
        &self,
        profile: &str,
        site: &str,
        username: &str,
        password: &str,
    ) -> Result<(String, bool), Failure> {
        let origin = origin::origin(site).ok_or(Failure::InvalidOrigin)?;
        if password.is_empty() {
            return Err(Failure::InvalidPassword);
        }
        self.with(profile, |state, key| {
            let existing = state
                .index
                .entries
                .iter_mut()
                .find(|entry| entry.origin == origin && entry.username == username);
            let (id, created) = if let Some(entry) = existing {
                entry.updated_at = now();
                (entry.id.clone(), false)
            } else {
                let id = new_id().ok_or(Failure::Unavailable(NO_ENCRYPTION))?;
                let at = now();
                state.index.entries.push(Entry {
                    id: id.clone(),
                    origin: origin.clone(),
                    username: username.to_owned(),
                    created_at: at,
                    updated_at: at,
                    last_used_at: None,
                });
                (id, true)
            };
            let sealed = seal_value(key, "password", &id, &origin, password)
                .ok_or(Failure::Unavailable(NO_ENCRYPTION))?;
            state.passwords.insert(id.clone(), sealed);
            Ok(((id, created), true))
        })
    }

    /// Save a login that a person typed, unless the site has one of that username. A site without a scheme is taken
    /// to be of `https`.
    pub fn create(
        &self,
        profile: &str,
        site: &str,
        username: &str,
        password: &str,
        note: &str,
    ) -> Result<(), Failure> {
        let site = site.trim();
        let site = if site.contains("://") {
            site.to_owned()
        } else {
            format!("https://{site}")
        };
        let origin = origin::origin(&site).ok_or(Failure::InvalidOrigin)?;
        if password.is_empty() {
            return Err(Failure::InvalidPassword);
        }
        let entries = self.list(profile)?.0;
        if entries
            .iter()
            .any(|entry| entry.origin == origin && entry.username == username)
        {
            return Err(Failure::Duplicate);
        }
        let (id, _) = self.add(profile, &origin, username, password)?;
        if note.is_empty() {
            Ok(())
        } else {
            self.change(profile, &id, None, None, Some(note))
        }
    }

    /// Change the entry `id`: any of its username, password and note; an empty note removes it.
    pub fn change(
        &self,
        profile: &str,
        id: &str,
        username: Option<&str>,
        password: Option<&str>,
        note: Option<&str>,
    ) -> Result<(), Failure> {
        if password.is_some_and(str::is_empty) {
            return Err(Failure::InvalidPassword);
        }
        self.with(profile, |state, key| {
            let entries = &state.index.entries;
            let at = entries.iter().position(|entry| entry.id == id);
            let at = at.ok_or(Failure::NotFound)?;
            let origin = entries[at].origin.clone();
            if let Some(username) = username
                && entries.iter().any(|entry| {
                    entry.id != id && entry.origin == origin && entry.username == username
                })
            {
                return Err(Failure::Duplicate);
            }
            let no_encryption = Failure::Unavailable(NO_ENCRYPTION);
            if let Some(password) = password {
                let sealed = seal_value(key, "password", id, &origin, password)
                    .ok_or_else(|| no_encryption.clone())?;
                state.passwords.insert(id.to_owned(), sealed);
            }
            match note {
                Some("") => {
                    state.notes.remove(id);
                }
                Some(note) => {
                    let sealed = seal_value(key, "note", id, &origin, note).ok_or(no_encryption)?;
                    state.notes.insert(id.to_owned(), sealed);
                }
                None => {}
            }
            let entry = &mut state.index.entries[at];
            if let Some(username) = username {
                username.clone_into(&mut entry.username);
            }
            entry.updated_at = now();
            Ok(((), true))
        })
    }

    pub fn mark_used(&self, profile: &str, id: &str) -> Result<(), Failure> {
        self.with(profile, |state, _| {
            let entry = state.index.entries.iter_mut().find(|entry| entry.id == id);
            entry.ok_or(Failure::NotFound)?.last_used_at = Some(now());
            Ok(((), true))
        })
    }

    pub fn remove(&self, profile: &str, id: &str) -> Result<(), Failure> {
        self.with(profile, |state, _| {
            let before = state.index.entries.len();
            state.index.entries.retain(|entry| entry.id != id);
            if state.index.entries.len() == before {
                return Err(Failure::NotFound);
            }
            state.passwords.remove(id);
            state.notes.remove(id);
            Ok(((), true))
        })
    }

    pub fn add_never(&self, profile: &str, site: &str) -> Result<(), Failure> {
        let origin = origin::origin(site).ok_or(Failure::InvalidOrigin)?;
        self.with(profile, |state, _| {
            let never = &mut state.index.never_origins;
            let new = !never.contains(&origin);
            if new {
                never.push(origin);
            }
            Ok(((), new))
        })
    }

    pub fn remove_never(&self, profile: &str, origin: &str) -> Result<(), Failure> {
        self.with(profile, |state, _| {
            let before = state.index.never_origins.len();
            state.index.never_origins.retain(|held| held != origin);
            Ok(((), state.index.never_origins.len() != before))
        })
    }

    pub fn import(&self, profile: &str, rows: &[Row]) -> Result<Summary, Failure> {
        self.with(profile, |state, key| {
            let mut summary = Summary::default();
            let at = now();
            for row in rows {
                let Some(origin) = origin::origin(&row.url).filter(|_| !row.password.is_empty())
                else {
                    summary.invalid += 1;
                    continue;
                };
                let username = row.username.as_str();
                let existing = state
                    .index
                    .entries
                    .iter()
                    .find(|entry| entry.origin == origin && entry.username == username);
                if let Some(entry) = existing {
                    let held = state
                        .passwords
                        .get(&entry.id)
                        .and_then(|sealed| open_value(key, "password", entry, sealed));
                    if held.as_deref() == Some(row.password.as_str()) {
                        summary.duplicates += 1;
                    } else {
                        summary.conflicts += 1;
                    }
                    continue;
                }
                let no_encryption = Failure::Unavailable(NO_ENCRYPTION);
                let id = new_id().ok_or_else(|| no_encryption.clone())?;
                let sealed = seal_value(key, "password", &id, &origin, &row.password)
                    .ok_or_else(|| no_encryption.clone())?;
                state.passwords.insert(id.clone(), sealed);
                if !row.note.is_empty() {
                    let sealed =
                        seal_value(key, "note", &id, &origin, &row.note).ok_or(no_encryption)?;
                    state.notes.insert(id.clone(), sealed);
                }
                state.index.entries.push(Entry {
                    id,
                    origin,
                    username: username.to_owned(),
                    created_at: row.created_at.map_or(at, |created| created.clamp(0, at)),
                    updated_at: at,
                    last_used_at: None,
                });
                summary.imported += 1;
            }
            Ok((summary, summary.imported > 0))
        })
    }

    /// Remove the vault of a profile, whatever state it is in; the keyring is not asked.
    pub fn delete(&self, profile: &str) -> Result<(), Failure> {
        let file = self.file(profile)?;
        let _held = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(Failure::Unavailable(UNDELETED))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::browser::import::sources::tests::scratch;
    use crate::browser::passwords::key::tests::stand_in;

    pub fn vaults(name: &str) -> (Vaults, PathBuf) {
        let root = scratch(name);
        fs::create_dir_all(&root).expect("directory");
        let vaults = Vaults::new(Some(root.join("vaults")), stand_in(&root));
        (vaults, root)
    }

    #[test]
    fn logins_are_sealed_and_bound_to_their_entry() {
        let (vaults, root) = vaults("vault-sealed");
        let (id, created) = vaults
            .add("default", "https://example.com/in", "marta", "s3cret-pass")
            .expect("saved");
        assert!(created);
        vaults
            .change("default", &id, None, None, Some("the note"))
            .expect("noted");
        let (other, _) = vaults
            .add("default", "https://example.net", "marta", "other-pass")
            .expect("saved");
        let file = root.join("vaults/default.json");
        let text = fs::read_to_string(&file).expect("file");
        for told in ["s3cret-pass", "marta", "example.com", "the note"] {
            assert!(!text.contains(told), "{told} is in the file");
        }
        let mode = fs::metadata(&file).expect("file").permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o600
        );
        assert_eq!(
            vaults.password("default", &id).as_deref(),
            Ok("s3cret-pass")
        );
        assert_eq!(vaults.note("default", &id).as_deref(), Ok("the note"));
        assert_eq!(vaults.note("default", &other).as_deref(), Ok(""));
        // A password copied under another entry does not open.
        let mut persisted: Persisted = serde_json::from_str(&text).expect("read");
        let sealed = persisted.passwords[&id].clone();
        persisted.passwords.insert(other.clone(), sealed);
        fs::write(&file, serde_json::to_vec(&persisted).expect("written")).expect("write");
        assert_eq!(
            vaults.password("default", &other),
            Err(Failure::Unavailable(UNSEALABLE))
        );
        // Each profile has its own.
        assert_eq!(vaults.list("profile-1"), Ok(Default::default()));
    }

    #[test]
    fn the_same_site_and_username_is_updated_and_another_is_refused() {
        let (vaults, _root) = vaults("vault-update");
        let add = |username: &str, password: &str| {
            vaults
                .add("default", "https://example.com", username, password)
                .expect("saved")
        };
        let (first, _) = add("a", "one");
        assert_eq!(add("a", "two"), (first.clone(), false));
        assert_eq!(vaults.password("default", &first).as_deref(), Ok("two"));
        let (second, _) = add("b", "three");
        assert_eq!(
            vaults.change("default", &second, Some("a"), None, None),
            Err(Failure::Duplicate)
        );
        vaults.remove("default", &first).expect("removed");
        assert_eq!(vaults.list("default").map(|all| all.0.len()), Ok(1));
        assert_eq!(
            vaults.add("default", "file:///x", "a", "b"),
            Err(Failure::InvalidOrigin)
        );
    }

    #[test]
    fn a_site_is_never_asked_about_until_it_is_taken_off() {
        let (vaults, _root) = vaults("vault-never");
        vaults
            .add_never("default", "https://example.org/x")
            .expect("never");
        let never = || vaults.list("default").expect("listed").1;
        assert_eq!(never(), ["https://example.org"]);
        vaults
            .remove_never("default", "https://example.org")
            .expect("removed");
        assert_eq!(never(), [] as [String; 0]);
    }

    #[test]
    fn a_vault_that_cannot_be_opened_is_never_written_over() {
        let (vaults, root) = vaults("vault-closed");
        vaults
            .add("default", "https://example.com", "a", "one")
            .expect("saved");
        let file = root.join("vaults/default.json");
        let kept = fs::read(&file).expect("file");
        let again = || Vaults::new(Some(root.join("vaults")), stand_in(&root));
        // A locked keyring.
        fs::write(root.join("locked"), "").expect("locked");
        assert_eq!(
            again().add("default", "https://example.com", "b", "two"),
            Err(Failure::Unavailable(NO_ENCRYPTION))
        );
        fs::remove_file(root.join("locked")).expect("unlocked");
        // A keyring that lost the key: none is made, for no vault would open with it.
        fs::remove_file(root.join("kept")).expect("lost");
        assert_eq!(
            again().add("profile-1", "https://example.com", "b", "two"),
            Err(Failure::Unavailable(UNSEALABLE))
        );
        assert!(!root.join("kept").exists());
        assert_eq!(fs::read(&file).expect("file"), kept);
        // Another key.
        fs::write(root.join("kept"), STANDARD.encode([7; LENGTH])).expect("key");
        assert_eq!(
            again().add("default", "https://example.com", "b", "two"),
            Err(Failure::Unavailable(UNSEALABLE))
        );
        assert_eq!(fs::read(&file).expect("file"), kept);
        // Deleting works whatever state it is in.
        again().delete("default").expect("deleted");
        assert!(!file.exists());
        assert!(!again().has_vault("default"));
    }

    #[test]
    fn an_import_keeps_what_is_saved() {
        let (vaults, _root) = vaults("vault-import");
        vaults
            .add("default", "https://example.com", "a", "one")
            .expect("saved");
        let row = |url: &str, username: &str, password: &str| Row {
            url: url.to_owned(),
            username: username.to_owned(),
            password: password.to_owned(),
            note: String::new(),
            created_at: Some(5),
        };
        let rows = [
            row("https://example.com/x", "a", "one"),
            row("https://example.com", "a", "two"),
            row("https://example.com", "b", "three"),
            row("not a site", "c", "four"),
            row("https://example.com", "d", ""),
        ];
        let summary = vaults.import("default", &rows).expect("imported");
        assert_eq!(
            summary,
            Summary {
                imported: 1,
                duplicates: 1,
                conflicts: 1,
                invalid: 2,
                undecryptable: 0,
            }
        );
        let entries = vaults.list("default").expect("listed").0;
        assert_eq!(entries[1].created_at, 5);
        assert_eq!(
            vaults.password("default", &entries[0].id).as_deref(),
            Ok("one")
        );
    }
}
