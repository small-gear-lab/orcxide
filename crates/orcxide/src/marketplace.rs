// Ported from Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/plugins/catalog/plugin-marketplace.ts, src/main/plugins/catalog/plugin-marketplace-store.ts,
//   plugin-marketplace-fetch.ts, plugin-marketplace-service.ts, plugin-marketplace-installer.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Catalogs of plugins: git repositories with an index, which name the repository of each plugin. Only the index and
//! the files of a plugin are read, as blobs, so no hook or filter of a repository runs.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};
use crate::plugins::{Manifest, agree};

pub mod images;
pub mod release;

use images::{Image, Slot};
use release::{Release, content_hash, offered};

/// The version that releases are held against.
pub const HOST: &str = env!("CARGO_PKG_VERSION");

/// The index at the root of the repository of a catalog.
pub const INDEX: &str = "orcxide-marketplace.json";
const INDEX_LIMIT: u64 = 16 * 1024 * 1024;
const PLUGIN_LIMIT: u64 = 64 * 1024 * 1024;
const FILE_LIMIT: usize = 2_000;
const ENTRY_LIMIT: usize = 2_048;
const SOURCE_LIMIT: usize = 64;

/// A branch, tag or commit of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
}

/// Where the files of a plugin are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntrySource {
    pub kind: Kind,
    pub url: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    /// The directory of the repository that holds `plugin.toml`; its root without this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Git,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// `publisher.id`, which is also the name of its directory.
    pub id: String,
    pub source: EntrySource,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub categories: Vec<String>,
    /// The releases the catalog vouches for, the newest first. Without any, the head of `ref` is installed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub releases: Vec<Release>,
}

impl Entry {
    pub fn release(&self) -> Option<&Release> {
        offered(&self.releases, HOST)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub name: String,
    pub owner: String,
    pub plugins: Vec<Entry>,
}

/// A catalog that was added, as it was read last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub source: Source,
    pub commit: String,
    pub index: Index,
    /// By id: the commit its `ref` named when the catalog was read last, for those that are installed.
    #[serde(default)]
    pub latest: BTreeMap<String, String>,
}

/// Where an installed plugin came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub catalog: String,
    pub commit: String,
    /// The repository the files came from.
    #[serde(default)]
    pub url: String,
    /// The version that this one replaced, which is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
    /// The kept version is the one that the user rolled back from.
    #[serde(default)]
    pub rolled_back: bool,
}

/// What is kept of a version that was replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Previous {
    pub catalog: String,
    pub commit: String,
    pub url: String,
    /// The hash of its files, which they must still have to be put back.
    pub hash: String,
}

/// Whether `new` runs something, or gives the agents a server, that `old` does not.
fn brings_commands(old: &Manifest, new: &Manifest) -> bool {
    let runs = |manifest: &Manifest| -> Vec<(String, String)> {
        let actions = manifest.commands.iter().chain(&manifest.panels);
        actions.map(|a| (a.title.clone(), a.run.clone())).collect()
    };
    let before = runs(old);
    let servers = &old.mcp_servers;
    runs(new).iter().any(|run| !before.contains(run))
        || new.mcp_servers.iter().any(|one| !servers.contains(one))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub catalogs: Vec<Catalog>,
    pub installed: BTreeMap<String, Installed>,
    /// By id: the release that was first seen, as `version@commit`, and when.
    pub seen: BTreeMap<String, (String, u64)>,
}

/// The files of a plugin that were read and wait for the consent of the user.
#[derive(Debug)]
pub struct Staged {
    pub id: String,
    pub catalog: String,
    pub source: EntrySource,
    pub commit: String,
    /// `plugin.toml`, which is what is agreed to.
    pub text: String,
    pub manifest: Manifest,
    files: Scratch,
}

/// A directory that is removed when it is no longer held.
#[derive(Debug)]
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn said(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// HTTPS and SSH, as in Orca. A repository of this machine only where the catalog that names it is one too.
fn allowed(url: &str, local: bool) -> bool {
    let scp = url.split_once(':').is_some_and(|(host, path)| {
        host.contains('@')
            && !host.contains('/')
            && !path.starts_with(':')
            && !path.starts_with("//")
    });
    !url.starts_with('-')
        && !url.contains(char::is_whitespace)
        && (url.starts_with("https://")
            || url.starts_with("ssh://")
            || scp
            || (local && url.starts_with("file://")))
}

fn allowed_ref(git_ref: &str) -> bool {
    !git_ref.is_empty()
        && !git_ref.starts_with('-')
        && !git_ref.contains(|c: char| c.is_whitespace() || ":?*[\\^~".contains(c))
}

/// `publisher.id`, each of lowercase letters, digits and single dashes.
fn qualified(id: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part.len() <= 64
            && part.split('-').all(|word| {
                !word.is_empty()
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
    };
    id.split_once('.')
        .is_some_and(|(publisher, id)| part(publisher) && part(id))
}

/// A relative path that stays inside of where it starts.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(name) if name != ".git"))
}

fn checked(index: Index, local: bool) -> Result<Index, String> {
    if index.plugins.len() > ENTRY_LIMIT {
        return Err(tr("The catalog lists too many plugins.").to_owned());
    }
    let mut ids = std::collections::BTreeSet::new();
    for entry in &index.plugins {
        let source = &entry.source;
        let good = qualified(&entry.id)
            && ids.insert(&entry.id)
            && allowed(&source.url, local)
            && allowed_ref(&source.git_ref)
            && source.path.as_deref().is_none_or(inside)
            && entry.releases.iter().all(|release| {
                let mut images = release.images.iter().flat_map(images::Images::all);
                release.well_formed() && images.all(|(_, image)| inside(&image.path))
            });
        if !good {
            return Err(trf(
                "The catalog has a plugin that cannot be used: {}",
                &[&entry.id],
            ));
        }
    }
    Ok(index)
}

fn git(directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(arguments)
        .current_dir(directory)
        .env("GIT_TERMINAL_PROMPT", "0")
        // No `ext::` or other helpers, which run programs.
        .env("GIT_ALLOW_PROTOCOL", "https:ssh:file")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .output()
        .map_err(said)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(error.lines().last().unwrap_or("git").to_owned())
}

fn line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// The catalogs and what was installed from them, in the directory of the configuration.
#[derive(Debug, Clone)]
pub struct Market {
    config: PathBuf,
}

impl Market {
    /// `config` is the directory that holds `plugins`.
    pub const fn new(config: PathBuf) -> Self {
        Self { config }
    }

    pub fn plugins(&self) -> PathBuf {
        self.config.join("plugins")
    }

    fn file(&self) -> PathBuf {
        self.config.join("marketplaces.json")
    }

    pub fn load(&self) -> Result<Store, String> {
        match fs::read(self.file()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(said),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
            Err(error) => Err(said(error)),
        }
    }

    fn save(&self, store: &Store) -> Result<(), String> {
        fs::create_dir_all(&self.config).map_err(said)?;
        let new = self.file().with_extension("new");
        fs::write(&new, serde_json::to_vec_pretty(store).map_err(said)?).map_err(said)?;
        fs::rename(new, self.file()).map_err(said)
    }

    fn scratch(&self) -> Result<Scratch, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let directory = self.config.join("plugin-staging").join(name);
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).map_err(said)?;
        Ok(Scratch(directory))
    }

    /// Fetch `source` into a repository of `scratch`, and say which commit it is.
    fn fetch(scratch: &Scratch, url: &str, git_ref: &str) -> Result<(PathBuf, String), String> {
        let repository = scratch.0.join("git");
        fs::create_dir_all(&repository).map_err(said)?;
        git(&repository, &["init", "--quiet", "--bare"])?;
        git(
            &repository,
            &[
                "fetch",
                "--quiet",
                "--depth=1",
                "--no-tags",
                "--",
                url,
                git_ref,
            ],
        )?;
        let commit = git(&repository, &["rev-parse", "--verify", "FETCH_HEAD^0"])?;
        Ok((repository, line(&commit)))
    }

    fn read_catalog(&self, source: &Source) -> Result<Catalog, String> {
        if !allowed(&source.url, true) || !allowed_ref(&source.git_ref) {
            return Err(tr("A git URL uses HTTPS or SSH.").to_owned());
        }
        let scratch = self.scratch()?;
        let (repository, commit) = Self::fetch(&scratch, &source.url, &source.git_ref)?;
        let object = format!("{commit}:{INDEX}");
        let size = git(&repository, &["cat-file", "-s", &object])
            .map_err(|_| trf("{} not found", &[INDEX]))?;
        if line(&size)
            .parse::<u64>()
            .map_or(true, |size| size > INDEX_LIMIT)
        {
            return Err(trf("{} exceeds its size limit", &[INDEX]));
        }
        let bytes = git(&repository, &["cat-file", "blob", &object])?;
        let index = serde_json::from_slice(&bytes).map_err(|error| format!("{INDEX}: {error}"))?;
        let index = checked(index, source.url.starts_with("file://"))?;
        self.read_pictures(&repository, &commit, &index)?;
        Ok(Catalog {
            source: source.clone(),
            commit,
            index,
            latest: BTreeMap::new(),
        })
    }

    /// The commit that the `ref` of `source` names now.
    fn latest(&self, source: &EntrySource) -> Result<String, String> {
        let scratch = self.scratch()?;
        let peeled = format!("{}^{{}}", source.git_ref);
        let listed = git(
            &scratch.0,
            &["ls-remote", "--", &source.url, &source.git_ref, &peeled],
        )?;
        let listed = String::from_utf8_lossy(&listed);
        let found = listed
            .lines()
            .find(|found| found.ends_with("^{}"))
            .or_else(|| listed.lines().next())
            .and_then(|found| found.split_whitespace().next());
        // A commit is no name that the remote lists.
        Ok(found.unwrap_or(&source.git_ref).to_owned())
    }

    fn pictures(&self) -> PathBuf {
        self.config.join("plugin-images")
    }

    /// The file of a picture of a catalog that was read and fits.
    pub fn picture(&self, image: &Image) -> Option<PathBuf> {
        let formats = ["png", "jpg", "webp"].into_iter();
        let files = formats.map(|ext| self.pictures().join(format!("{}.{ext}", image.sha256)));
        { files }.find(|file| file.is_file())
    }

    /// Keep the pictures that the catalog names: files of its repository at the commit that was read, whose bytes
    /// are those it vouches for.
    fn read_pictures(&self, repository: &Path, commit: &str, index: &Index) -> Result<(), String> {
        for entry in &index.plugins {
            let Some(images) = entry.release().and_then(|release| release.images.as_ref()) else {
                continue;
            };
            let mut total = 0;
            for (slot, image) in images.all() {
                let object = format!("{commit}:{}", image.path);
                let Ok(size) = git(repository, &["cat-file", "-s", &object]) else {
                    continue;
                };
                let size = line(&size).parse().unwrap_or(u64::MAX);
                if size > slot.limit() || total + size > images::TOTAL {
                    continue;
                }
                total += size;
                if self.picture(image).is_none() {
                    self.keep_picture(repository, &object, slot, image)?;
                }
            }
        }
        Ok(())
    }

    fn keep_picture(
        &self,
        repository: &Path,
        object: &str,
        slot: Slot,
        image: &Image,
    ) -> Result<(), String> {
        let bytes = git(repository, &["cat-file", "blob", object])?;
        let Some(format) = images::fits(slot, &bytes) else {
            return Ok(());
        };
        if release::sha256(&bytes) != image.sha256 {
            return Ok(());
        }
        fs::create_dir_all(self.pictures()).map_err(said)?;
        let name = format!("{}.{}", image.sha256, format.extension());
        fs::write(self.pictures().join(name), bytes).map_err(said)
    }

    /// Remove the pictures that no catalog names any more.
    fn drop_pictures(&self, store: &Store) {
        let entries = store.catalogs.iter().flat_map(|c| &c.index.plugins);
        let images = entries
            .flat_map(|entry| &entry.releases)
            .filter_map(|release| release.images.as_ref());
        let named: std::collections::BTreeSet<&str> = images
            .flat_map(|images| images.all().map(|(_, image)| image.sha256.as_str()))
            .collect();
        for file in fs::read_dir(self.pictures())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if !named.contains(name.split('.').next().unwrap_or_default()) {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    /// Read a catalog again, or for the first time, and look for newer versions of what was installed from it.
    pub fn refresh(&self, source: &Source) -> Result<(), String> {
        let mut store = self.load()?;
        let known = store.catalogs.iter().position(|c| c.source == *source);
        if known.is_none() && store.catalogs.len() >= SOURCE_LIMIT {
            return Err(tr("No more catalogs can be added.").to_owned());
        }
        let mut catalog = self.read_catalog(source)?;
        for entry in &catalog.index.plugins {
            let installed = store.installed.get(&entry.id);
            if installed.is_some_and(|i| i.catalog == source.url) {
                let latest = match entry.release() {
                    Some(release) => release.commit.clone(),
                    None => self.latest(&entry.source)?,
                };
                catalog.latest.insert(entry.id.clone(), latest);
            }
        }
        match known {
            Some(at) => store.catalogs[at] = catalog,
            None => store.catalogs.push(catalog),
        }
        self.save(&store)?;
        self.drop_pictures(&store);
        Ok(())
    }

    /// Forget a catalog. What was installed from it stays, and is not updated.
    pub fn remove_catalog(&self, source: &Source) -> Result<(), String> {
        let mut store = self.load()?;
        store.catalogs.retain(|catalog| catalog.source != *source);
        self.save(&store)?;
        self.drop_pictures(&store);
        Ok(())
    }

    /// Write the files of `commit` under `path` into `into`, which holds nothing else.
    fn write_files(
        repository: &Path,
        commit: &str,
        path: Option<&str>,
        into: &Path,
    ) -> Result<(), String> {
        let tree = path.map_or_else(|| commit.to_owned(), |path| format!("{commit}:{path}"));
        let listed = git(
            repository,
            &["ls-tree", "-r", "-z", "-l", "--full-tree", &tree],
        )?;
        let listed = String::from_utf8(listed).map_err(said)?;
        let mut total = 0;
        for (at, found) in listed.split_terminator('\0').enumerate() {
            let (about, name) = found.split_once('\t').ok_or("git ls-tree")?;
            let mut about = about.split_whitespace();
            let (mode, object) = (about.next(), about.nth(1));
            let size: u64 = about
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(u64::MAX);
            total = size.saturating_add(total);
            if at >= FILE_LIMIT || total > PLUGIN_LIMIT {
                return Err(tr("The plugin is too large.").to_owned());
            }
            // Links and submodules could point out of the plugin.
            let (Some(mode @ ("100644" | "100755")), Some(object), true) =
                (mode, object, inside(name))
            else {
                return Err(trf(
                    "The plugin holds a file that cannot be installed: {}",
                    &[name],
                ));
            };
            let file = into.join(name);
            fs::create_dir_all(file.parent().ok_or("path")?).map_err(said)?;
            let bytes = git(repository, &["cat-file", "blob", object])?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(if mode == "100755" { 0o755 } else { 0o644 })
                .open(file)
                .and_then(|mut file| file.write_all(&bytes))
                .map_err(said)?;
        }
        Ok(())
    }

    /// Read the files of a plugin of a catalog. Nothing is installed by this.
    pub fn stage(&self, catalog: &str, entry: &Entry) -> Result<Staged, String> {
        let source = &entry.source;
        if !qualified(&entry.id)
            || !allowed(&source.url, catalog.starts_with("file://"))
            || !allowed_ref(&source.git_ref)
            || !source.path.as_deref().is_none_or(inside)
        {
            return Err(trf(
                "The catalog has a plugin that cannot be used: {}",
                &[&entry.id],
            ));
        }
        let release = entry.release();
        if let Some(minimum) = release
            .filter(|r| !r.fits(HOST))
            .and_then(|r| r.minimum.as_ref())
        {
            return Err(trf("Needs orcxide {}", &[minimum]));
        }
        let wanted = release.map_or(source.git_ref.as_str(), |release| &release.commit);
        let scratch = self.scratch()?;
        let (repository, commit) = Self::fetch(&scratch, &source.url, wanted)?;
        if release.is_some_and(|release| release.commit != commit) {
            return Err(
                tr("The plugin source no longer matches the catalog release commit.").to_owned(),
            );
        }
        let files = scratch.0.join("files");
        fs::create_dir_all(&files).map_err(said)?;
        Self::write_files(&repository, &commit, source.path.as_deref(), &files)?;
        let text = fs::read_to_string(files.join("plugin.toml"))
            .map_err(|_| trf("{} not found", &["plugin.toml"]))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|error| format!("plugin.toml: {error}"))?;
        if let Some(release) = release {
            if content_hash(&files)? != release.content_hash {
                return Err(tr("The plugin bytes do not match the catalog release.").to_owned());
            }
            if manifest.version != release.version {
                return Err(
                    tr("The manifest version does not match the catalog release.").to_owned(),
                );
            }
        }
        Ok(Staged {
            id: entry.id.clone(),
            catalog: catalog.to_owned(),
            source: source.clone(),
            commit,
            text,
            manifest,
            files: scratch,
        })
    }

    /// Whether the user is to agree to what was staged. As in Orca, an update of a plugin that the user agreed to,
    /// from the same repository, that brings no command of its own keeps what was agreed to.
    pub fn wants_consent(&self, staged: &Staged) -> bool {
        let kept = self.load().is_ok_and(|store| {
            let installed = store.installed.get(&staged.id);
            installed.is_some_and(|installed| installed.catalog == staged.catalog)
        }) && !self.moved(staged);
        let agreed = crate::plugins::list(&self.plugins()).0;
        let previous = agreed
            .into_iter()
            .find(|plugin| plugin.name == staged.id && plugin.enabled);
        let Some(previous) = previous.filter(|_| kept) else {
            return true;
        };
        brings_commands(&previous.manifest, &staged.manifest)
    }

    /// Whether what was staged comes from another repository than what is installed.
    fn moved(&self, staged: &Staged) -> bool {
        self.load().is_ok_and(|store| {
            let installed = store.installed.get(&staged.id);
            installed.is_some_and(|i| !i.url.is_empty() && i.url != staged.source.url)
        })
    }

    /// Put what was staged in place and enable it: called once the user agreed to what `plugin.toml` says.
    pub fn install(&self, staged: &Staged) -> Result<(), String> {
        let mut store = self.load()?;
        let target = self.plugins().join(&staged.id);
        let mut previous = None;
        if target.symlink_metadata().is_ok() {
            let Some(old) = store.installed.get(&staged.id) else {
                return Err(trf(
                    "A plugin {} that was not installed from a catalog is there already.",
                    &[&staged.id],
                ));
            };
            // The same version again keeps what was kept before.
            if old.commit == staged.commit {
                previous.clone_from(&old.previous);
                fs::remove_dir_all(&target).map_err(said)?;
            } else {
                previous = self.set_aside(&staged.id, old)?;
            }
        }
        fs::create_dir_all(self.plugins()).map_err(said)?;
        fs::rename(staged.files.0.join("files"), &target).map_err(said)?;
        store.installed.insert(
            staged.id.clone(),
            Installed {
                catalog: staged.catalog.clone(),
                commit: staged.commit.clone(),
                url: staged.source.url.clone(),
                previous,
                rolled_back: false,
            },
        );
        for catalog in &mut store.catalogs {
            if catalog.source.url == staged.catalog {
                catalog
                    .latest
                    .insert(staged.id.clone(), staged.commit.clone());
            }
        }
        self.save(&store)?;
        agree(&self.plugins(), &staged.id, Some(&staged.text))
    }

    /// Delete a plugin that was installed from a catalog, and the consent to it.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut store = self.load()?;
        if !qualified(id) || store.installed.remove(id).is_none() {
            return Err(trf("{} was not installed from a catalog.", &[id]));
        }
        store.seen.remove(id);
        agree(&self.plugins(), id, None)?;
        match fs::remove_dir_all(self.plugins().join(id)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(said(error)),
            _ => {}
        }
        self.drop_kept(id);
        self.save(&store)
    }
}

pub mod rollback;
pub mod update;

pub use update::{Held, Reason, Updates};

#[cfg(test)]
pub mod tests {
    use super::*;

    fn run(directory: &Path, arguments: &[&str]) {
        let done = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(arguments)
            .current_dir(directory)
            .output()
            .expect("git");
        assert!(done.status.success(), "{arguments:?}");
    }

    pub fn head(directory: &Path) -> String {
        line(&git(directory, &["rev-parse", "HEAD"]).expect("head"))
    }

    pub fn commit(directory: &Path, files: &[(&str, &str)]) {
        fs::create_dir_all(directory).expect("directory");
        if !directory.join(".git").exists() {
            run(directory, &["init", "--quiet", "-b", "main"]);
        }
        for (name, text) in files {
            fs::write(directory.join(name), text).expect("write");
        }
        run(directory, &["add", "-A"]);
        run(directory, &["commit", "--quiet", "-m", "c"]);
    }

    pub fn url(directory: &Path) -> String {
        format!("file://{}", directory.display())
    }

    /// A catalog with one plugin, both repositories of this machine.
    pub fn catalog(root: &Path) -> Source {
        let plugin = root.join("plugin");
        commit(
            &plugin,
            &[(
                "plugin.toml",
                "description = \"d\"\n[[commands]]\ntitle = \"Say\"\nrun = \"echo one\"\n",
            )],
        );
        let index = format!(
            r#"{{"name":"Test","owner":"t","plugins":[{{"id":"t.say","description":"Says","source":{{"kind":"git","url":"{}","ref":"main"}}}}]}}"#,
            url(&plugin)
        );
        commit(&root.join("catalog"), &[(INDEX, &index)]);
        Source {
            url: url(&root.join("catalog")),
            git_ref: "main".to_owned(),
        }
    }

    #[test]
    fn a_plugin_is_installed_updated_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-market-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = catalog(&root);
        let market = Market::new(root.join("config"));
        market.refresh(&source).expect("add");
        let entry = market.load().expect("store").catalogs[0].index.plugins[0].clone();
        let staged = market.stage(&source.url, &entry).expect("stage");
        // Nothing is there before the consent.
        assert!(!market.plugins().join("t.say").exists());
        assert!(market.wants_consent(&staged));
        market.install(&staged).expect("install");
        let listed = crate::plugins::list(&market.plugins()).0;
        assert!(listed[0].enabled && listed[0].name == "t.say");
        // The same commands keep the consent; another one is asked about.
        assert!(!market.wants_consent(&staged));

        commit(
            &root.join("plugin"),
            &[(
                "plugin.toml",
                "[[commands]]\ntitle = \"Say\"\nrun = \"echo two\"\n",
            )],
        );
        market.refresh(&source).expect("refresh");
        let store = market.load().expect("store");
        assert_ne!(
            store.catalogs[0].latest["t.say"],
            store.installed["t.say"].commit
        );
        let staged = market.stage(&source.url, &entry).expect("stage");
        // Dropped instead of installed, it leaves the old version.
        assert!(staged.text.contains("echo two"));
        assert!(market.wants_consent(&staged));
        market.install(&staged).expect("update");
        assert!(
            crate::plugins::list(&market.plugins()).0[0]
                .text
                .contains("echo two")
        );

        market.remove("t.say").expect("remove");
        assert!(crate::plugins::list(&market.plugins()).0.is_empty());
        market.remove_catalog(&source).expect("forget");
        assert_eq!(market.load().expect("store"), Store::default());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_could_reach_out_is_refused() {
        assert!(allowed("https://example.invalid/a.git", false));
        assert!(allowed("git@example.invalid:team/a.git", false));
        for url in [
            "-oProxyCommand=x",
            "ext::sh -c x",
            "/tmp/x",
            "file:///tmp/x",
            "http://a/b",
        ] {
            assert!(!allowed(url, false), "{url}");
        }
        assert!(!allowed_ref("--upload-pack=x") && !allowed_ref("main:refs/x"));
        assert!(qualified("acme.gleam-syntax"));
        for id in ["acme", "../a.b", "a.b/c", "A.b", ".a.b"] {
            assert!(!qualified(id), "{id}");
        }
        assert!(inside("plugins/a") && !inside("../a") && !inside("/a") && !inside("a/.git/b"));
    }

    #[test]
    fn a_plugin_with_a_link_is_refused_and_a_hand_made_one_is_not_replaced() {
        let root = std::env::temp_dir().join(format!("orcxide-market-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = catalog(&root);
        let market = Market::new(root.join("config"));
        market.refresh(&source).expect("add");
        let entry = market.load().expect("store").catalogs[0].index.plugins[0].clone();
        fs::create_dir_all(market.plugins().join("t.say")).expect("own");
        let staged = market.stage(&source.url, &entry).expect("stage");
        assert!(market.install(&staged).is_err());
        std::os::unix::fs::symlink("/etc/hostname", root.join("plugin/link")).expect("link");
        commit(&root.join("plugin"), &[]);
        assert!(market.stage(&source.url, &entry).is_err());
        drop(staged);
        assert_eq!(
            fs::read_dir(root.join("config/plugin-staging"))
                .expect("staging")
                .count(),
            0
        );
        let _ = fs::remove_dir_all(&root);
    }
}
