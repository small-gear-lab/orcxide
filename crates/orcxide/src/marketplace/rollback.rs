// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/plugins/installation/plugin-rollback-candidate.ts, plugin-install.ts, plugin-install-publication.ts,
//   plugin-current-pointer.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One version of a plugin is kept beside the installed one, and can be put back. What was rolled back from is kept
//! in its turn, and does not install unasked again.

use std::fs;
use std::path::PathBuf;

use super::release::content_hash;
use super::{Installed, Market, Previous, Store, said};
use crate::i18n::tr;
use crate::plugins::{Manifest, agree, list};

/// What a rollback would put back.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    /// Empty when its `plugin.toml` names none.
    pub version: String,
    /// `plugin.toml`, which is what is agreed to.
    pub text: String,
    pub manifest: Manifest,
    /// The commit and repository that it came from.
    pub commit: String,
    pub url: String,
    /// The plugin is enabled and the kept version runs what the installed one does not.
    pub asks: bool,
}

impl Market {
    /// Where the version that was replaced is kept: outside `plugins`, so that it is never listed or run.
    fn kept(&self, id: &str) -> PathBuf {
        self.config.join("plugin-previous").join(id)
    }

    /// Set aside the installed version of `id`, which `old` describes, in place of the one that was kept. Gives what
    /// is to be remembered of it.
    pub(super) fn set_aside(&self, id: &str, old: &Installed) -> Result<Option<Previous>, String> {
        let target = self.plugins().join(id);
        let kept = self.kept(id);
        let _ = fs::remove_dir_all(&kept);
        let hash = content_hash(&target).ok();
        fs::create_dir_all(self.config.join("plugin-previous")).map_err(said)?;
        fs::rename(&target, &kept).map_err(said)?;
        Ok(hash.map(|hash| Previous {
            catalog: old.catalog.clone(),
            commit: old.commit.clone(),
            url: old.url.clone(),
            hash,
        }))
    }

    pub(super) fn drop_kept(&self, id: &str) {
        let _ = fs::remove_dir_all(self.kept(id));
    }

    /// The version that "Roll back" would put back; none when there is none, or its files are no longer those that
    /// were installed.
    pub fn rollback_candidate(&self, store: &Store, id: &str) -> Option<Candidate> {
        let previous = store.installed.get(id)?.previous.as_ref()?;
        let kept = self.kept(id);
        if content_hash(&kept).ok()? != previous.hash {
            return None;
        }
        let text = fs::read_to_string(kept.join("plugin.toml")).ok()?;
        let manifest: Manifest = toml::from_str(&text).ok()?;
        let installed = list(&self.plugins()).0.into_iter().find(|p| p.name == id);
        let asks = installed.is_some_and(|installed| {
            installed.enabled && super::brings_commands(&installed.manifest, &manifest)
        });
        Some(Candidate {
            id: id.to_owned(),
            version: manifest.version.clone(),
            commit: previous.commit.clone(),
            url: previous.url.clone(),
            text,
            manifest,
            asks,
        })
    }

    /// Put the kept version back. It is enabled when the installed one was: what it asks for beyond that, the caller
    /// has shown to the user.
    pub fn roll_back(&self, id: &str) -> Result<(), String> {
        let mut store = self.load()?;
        let gone = || tr("no rollback version is available").to_owned();
        let candidate = self.rollback_candidate(&store, id).ok_or_else(gone)?;
        let now = store.installed.get(id).cloned().ok_or_else(gone)?;
        let previous = now.previous.clone().ok_or_else(gone)?;
        let enabled = list(&self.plugins())
            .0
            .iter()
            .any(|plugin| plugin.name == id && plugin.enabled);
        let target = self.plugins().join(id);
        let kept = self.kept(id);
        let aside = self
            .config
            .join("plugin-previous")
            .join(format!("{id}.old"));
        let _ = fs::remove_dir_all(&aside);
        let hash = content_hash(&target)?;
        fs::rename(&target, &aside).map_err(said)?;
        if let Err(error) = fs::rename(&kept, &target) {
            fs::rename(&aside, &target).map_err(said)?;
            return Err(said(error));
        }
        fs::rename(&aside, &kept).map_err(said)?;
        store.installed.insert(
            id.to_owned(),
            Installed {
                catalog: previous.catalog,
                commit: previous.commit,
                url: previous.url,
                previous: Some(Previous {
                    catalog: now.catalog,
                    commit: now.commit,
                    url: now.url,
                    hash,
                }),
                rolled_back: true,
            },
        );
        self.save(&store)?;
        agree(
            &self.plugins(),
            id,
            enabled.then_some(candidate.text.as_str()),
        )
    }

    /// Whether the version `version` of `id` is the one that the user rolled back from: only a newer one installs
    /// unasked.
    pub(super) fn rolled_back_from(&self, store: &Store, id: &str, version: &str) -> bool {
        let rolled = store.installed.get(id).is_some_and(|i| i.rolled_back);
        rolled
            && self
                .rollback_candidate(store, id)
                .is_some_and(|candidate| candidate.version == version)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::marketplace::Market;
    use crate::marketplace::tests::{catalog, commit};

    fn manifest(version: &str, run: &str) -> String {
        format!("version = \"{version}\"\n[[commands]]\ntitle = \"Say\"\nrun = \"{run}\"\n")
    }

    #[test]
    fn the_replaced_version_is_put_back_and_what_was_left_is_kept_in_its_turn() {
        let root = std::env::temp_dir().join(format!("orcxide-rollback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = catalog(&root);
        let market = Market::new(root.join("config"));
        market.refresh(&source).expect("add");
        let entry = market.load().expect("store").catalogs[0].index.plugins[0].clone();
        let install = |text: &str| {
            commit(&root.join("plugin"), &[("plugin.toml", text)]);
            let staged = market.stage(&source.url, &entry).expect("stage");
            market.install(&staged).expect("install");
        };
        let candidate = || market.rollback_candidate(&market.load().expect("store"), "t.say");
        let installed = || crate::plugins::list(&market.plugins()).0[0].clone();

        install(&manifest("1.0.0", "echo one"));
        assert!(candidate().is_none());
        assert!(market.roll_back("t.say").is_err());
        install(&manifest("2.0.0", "echo two"));
        // The same commit again does not take the place of what is kept.
        let staged = market.stage(&source.url, &entry).expect("stage");
        market.install(&staged).expect("install");
        let kept = candidate().expect("kept");
        assert_eq!((kept.version.as_str(), kept.asks), ("1.0.0", true));

        market.roll_back("t.say").expect("back");
        assert!(installed().enabled && installed().text.contains("echo one"));
        let store = market.load().expect("store");
        assert!(market.rolled_back_from(&store, "t.say", "2.0.0"));
        assert!(!market.rolled_back_from(&store, "t.say", "3.0.0"));
        assert_eq!(candidate().expect("kept").version, "2.0.0");

        // A version whose files changed is not put back.
        fs::write(root.join("config/plugin-previous/t.say/plugin.toml"), "").expect("write");
        assert!(candidate().is_none());
        // A later install ends the hold.
        install(&manifest("3.0.0", "echo one"));
        let store = market.load().expect("store");
        assert!(!market.rolled_back_from(&store, "t.say", "1.0.0"));

        market.remove("t.say").expect("remove");
        assert!(!root.join("config/plugin-previous/t.say").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
