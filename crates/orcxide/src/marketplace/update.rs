// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/plugins/catalog/plugin-auto-updater.ts, src/shared/plugins/catalog/plugin-update-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The updates that install unasked, as an editor's extensions do: those of enabled plugins to a release that the
//! catalog vouches for, that asks for nothing new and comes from the same repository.

use std::cmp::Ordering;

use super::release::{HOLD, compare};
use super::{Entry, HOST, Market, Store};
use crate::plugins::{Plugin, list};

/// Why an update waits for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// It runs what the installed version did not.
    Access,
    /// It comes from another repository.
    Repository,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updated {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub id: String,
    pub version: String,
    pub reason: Reason,
}

/// What one look did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Updates {
    pub updated: Vec<Updated>,
    pub held: Vec<Held>,
}

/// The listing of an installed plugin in the catalog it came from.
fn listing<'a>(store: &'a Store, plugin: &Plugin) -> Option<(&'a str, &'a Entry)> {
    let installed = store.installed.get(&plugin.name)?;
    let catalog = { store.catalogs.iter() }.find(|c| c.source.url == installed.catalog)?;
    let entry = { catalog.index.plugins.iter() }.find(|entry| entry.id == plugin.name)?;
    Some((&catalog.source.url, entry))
}

impl Market {
    /// Look for updates at the time `now`, in seconds, and install those that ask for nothing. `wanted` is asked
    /// again before each install, so that turning updates off stops a look that is under way.
    pub fn auto_update(&self, now: u64, wanted: &dyn Fn() -> bool) -> Result<Updates, String> {
        let mut done = Updates::default();
        let store = self.load()?;
        if store.installed.is_empty() {
            return Ok(done);
        }
        for catalog in &store.catalogs {
            // What was read before stays when this fails.
            if let Err(error) = self.refresh(&catalog.source) {
                eprintln!("orcxide: plugin catalog {}: {error}", catalog.source.url);
            }
        }
        for plugin in list(&self.plugins()).0 {
            match self.update_one(&plugin, now, wanted, &mut done) {
                Ok(()) => {}
                Err(error) => eprintln!("orcxide: plugin update of {}: {error}", plugin.name),
            }
        }
        Ok(done)
    }

    fn update_one(
        &self,
        plugin: &Plugin,
        now: u64,
        wanted: &dyn Fn() -> bool,
        done: &mut Updates,
    ) -> Result<(), String> {
        // A plugin that is not enabled is the user's to update.
        if !plugin.enabled || !wanted() {
            return Ok(());
        }
        let mut store = self.load()?;
        let Some((catalog, entry)) = listing(&store, plugin) else {
            return Ok(());
        };
        // Only releases: the head of a branch can move after the wait.
        let Some(release) = entry.release().filter(|release| release.fits(HOST)) else {
            return Ok(());
        };
        if compare(&release.version, &plugin.manifest.version) != Ordering::Greater {
            return Ok(());
        }
        // The user rolled back from this release.
        if self.rolled_back_from(&store, &plugin.name, &release.version) {
            return Ok(());
        }
        let (catalog, entry, version) =
            (catalog.to_owned(), entry.clone(), release.version.clone());
        let seen = format!("{version}@{}", release.commit);
        let since = match store.seen.get(&plugin.name) {
            Some((found, since)) if *found == seen => *since,
            _ => {
                store.seen.insert(plugin.name.clone(), (seen, now));
                self.save(&store)?;
                now
            }
        };
        if now.saturating_sub(since) < HOLD {
            return Ok(());
        }
        let staged = self.stage(&catalog, &entry)?;
        let reason = if self.moved(&staged) {
            Some(Reason::Repository)
        } else {
            self.wants_consent(&staged).then_some(Reason::Access)
        };
        let id = plugin.name.clone();
        if let Some(reason) = reason {
            done.held.push(Held {
                id,
                version,
                reason,
            });
        } else if wanted() {
            self.install(&staged)?;
            done.updated.push(Updated { id, version });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Held, Reason, Updated};
    use crate::marketplace::release::{HOLD, content_hash, sha256};
    use crate::marketplace::tests::{commit, head, url};
    use crate::marketplace::{INDEX, Market, Source, images};

    /// Publish a version of the plugin, and the catalog that vouches for it.
    fn publish(root: &Path, version: &str, run: &str, hash: Option<&str>) {
        let manifest =
            format!("version = \"{version}\"\n[[commands]]\ntitle = \"Say\"\nrun = \"{run}\"\n");
        let plugin = root.join("plugin");
        commit(&plugin, &[("plugin.toml", &manifest)]);
        let copy = root.join("copy");
        let _ = fs::remove_dir_all(&copy);
        fs::create_dir_all(&copy).expect("copy");
        fs::write(copy.join("plugin.toml"), &manifest).expect("write");
        let hash = hash.map_or_else(|| content_hash(&copy).expect("hash"), str::to_owned);
        let picture = images::tests::header(128, 128);
        fs::create_dir_all(root.join("catalog")).expect("catalog");
        fs::write(root.join("catalog/icon.png"), &picture).expect("icon");
        let index = format!(
            r#"{{"name":"Test","owner":"t","plugins":[{{"id":"t.say","source":{{"kind":"git","url":"{}","ref":"main"}},"releases":[{{"version":"{version}","commit":"{}","contentHash":"{hash}","images":{{"icon":{{"path":"icon.png","alt":"A","sha256":"{}"}}}}}}]}}]}}"#,
            url(&plugin),
            head(&plugin),
            sha256(&picture),
        );
        commit(&root.join("catalog"), &[(INDEX, &index)]);
    }

    fn start(name: &str) -> (std::path::PathBuf, Market, Source) {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        publish(&root, "1.0.0", "echo one", None);
        let source = Source {
            url: url(&root.join("catalog")),
            git_ref: "main".to_owned(),
        };
        let market = Market::new(root.join("config"));
        market.refresh(&source).expect("add");
        let entry = market.load().expect("store").catalogs[0].index.plugins[0].clone();
        let staged = market.stage(&source.url, &entry).expect("stage");
        market.install(&staged).expect("install");
        (root, market, source)
    }

    fn installed(market: &Market) -> String {
        crate::plugins::list(&market.plugins()).0[0].text.clone()
    }

    #[test]
    fn a_release_installs_once_it_has_stayed_listed() {
        let (root, market, _) = start("auto");
        let entry = market.load().expect("store").catalogs[0].index.plugins[0].clone();
        let icon = entry.releases[0]
            .images
            .as_ref()
            .and_then(|i| i.icon.clone());
        assert!(market.picture(&icon.expect("icon")).is_some());

        publish(&root, "1.1.0", "echo one", None);
        let looked = market.auto_update(1_000, &|| true).expect("look");
        assert_eq!((looked.updated.len(), looked.held.len()), (0, 0));
        assert!(installed(&market).contains("1.0.0"));
        let early = market.auto_update(1_000 + HOLD - 1, &|| true);
        assert_eq!(early.expect("look").updated.len(), 0);
        // Turned off, nothing is installed.
        let off = market.auto_update(1_000 + HOLD, &|| false).expect("look");
        assert_eq!(off.updated.len(), 0);
        let done = market.auto_update(1_000 + HOLD, &|| true).expect("look");
        let updated = Updated {
            id: "t.say".to_owned(),
            version: "1.1.0".to_owned(),
        };
        assert_eq!(done.updated, [updated]);
        assert!(installed(&market).contains("1.1.0"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_asks_for_more_or_is_not_what_was_vouched_for_is_not_installed() {
        let (root, market, source) = start("held");
        publish(&root, "2.0.0", "echo two", None);
        market.auto_update(0, &|| true).expect("look");
        let done = market.auto_update(HOLD, &|| true).expect("look");
        let held = Held {
            id: "t.say".to_owned(),
            version: "2.0.0".to_owned(),
            reason: Reason::Access,
        };
        assert_eq!(done.held, [held]);
        assert!(installed(&market).contains("echo one"));

        publish(&root, "3.0.0", "echo one", Some(&"0".repeat(64)));
        market.refresh(&source).expect("refresh");
        let entry = market.load().expect("store").catalogs[0].index.plugins[0].clone();
        assert!(market.stage(&source.url, &entry).is_err());
        market.auto_update(2 * HOLD, &|| true).expect("look");
        let done = market.auto_update(3 * HOLD, &|| true).expect("look");
        assert_eq!(done.updated.len(), 0);
        assert!(installed(&market).contains("1.0.0"));
        let _ = fs::remove_dir_all(&root);
    }
}
