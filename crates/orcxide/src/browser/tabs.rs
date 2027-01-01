//! Which workspace each tab of the browser is of, as the tabs of Orca are those of a worktree. One browser holds them
//! all, so that what is signed in to is so in every workspace; the window and the commands of an agent see those of
//! their own workspace. It is kept in the profile, for both.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::BrowserTab;

/// The file of the profile that holds it.
const KEPT: &str = "orcxide-tabs.json";

/// The file beside the profiles that says which of them the tab is of that each workspace shows: each profile has a
/// browser of its own, so this is where the window and the commands of an agent look first.
const FRONTS: &str = "orcxide-fronts.json";

fn fronts(root: &Path) -> BTreeMap<String, String> {
    fs::read(root.join(FRONTS))
        .ok()
        .and_then(|read| serde_json::from_slice(&read).ok())
        .unwrap_or_default()
}

/// The profile of the tab that `workspace` showed last, among the profiles under `root`.
pub fn front_profile(root: &Path, workspace: &str) -> Option<String> {
    fronts(root).remove(workspace)
}

/// Keep that `workspace` shows a tab of `profile`.
pub fn keep_front_profile(root: &Path, workspace: &str, profile: &str) {
    let mut kept = fronts(root);
    if kept.get(workspace).is_some_and(|kept| kept == profile) {
        return;
    }
    kept.insert(workspace.to_owned(), profile.to_owned());
    // It only says where to look first.
    if let Ok(written) = serde_json::to_vec(&kept) {
        let _ = fs::create_dir_all(root).and_then(|()| fs::write(root.join(FRONTS), written));
    }
}

/// What the keys of the workspaces on SSH hosts begin with.
pub const SSH: &str = "ssh:";

/// What the workspace `directory` on the SSH host `host` is kept as; a shell in none is one too.
pub fn ssh_key(host: &str, directory: Option<&Path>) -> String {
    let directory = directory.map_or_else(String::new, |path| path.display().to_string());
    format!("{SSH}{host}\n{directory}")
}

/// The SSH host of the workspace that is kept as `key`; none for one of this computer.
pub fn host_of(key: &str) -> Option<&str> {
    let (host, _) = key.strip_prefix(SSH)?.split_once('\n')?;
    Some(host)
}

/// What a workspace is kept as: its directory, or nothing for the one of no directory.
pub fn key(workspace: Option<&Path>) -> String {
    workspace.map_or_else(String::new, |path| path.display().to_string())
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tabs {
    /// The workspace of each tab, by the number the browser has for it.
    owners: BTreeMap<String, String>,
    /// The tab each workspace shows.
    shown: BTreeMap<String, String>,
    /// The tabs that are pinned.
    pinned: BTreeSet<String>,
}

impl Tabs {
    pub fn read(profile: &Path) -> Self {
        fs::read(profile.join(KEPT))
            .ok()
            .and_then(|read| serde_json::from_slice(&read).ok())
            .unwrap_or_default()
    }

    pub fn keep(&self, profile: &Path) -> Result<(), String> {
        let written = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        fs::write(profile.join(KEPT), written).map_err(|error| error.to_string())
    }

    /// Forget the tabs that are gone, and give each that a page opened to the workspace of that page. A workspace whose
    /// directory is gone holds nothing: its tabs are free to be taken.
    pub fn follow(&mut self, pages: &[BrowserTab]) {
        self.owners.retain(|id, owner| {
            pages.iter().any(|page| page.id == *id)
                // A directory of an SSH host cannot be looked for here.
                && (owner.is_empty() || owner.starts_with(SSH) || Path::new(owner).exists())
        });
        for page in pages {
            let opener = page.opener.as_ref();
            if let Some(owner) = opener.and_then(|opener| self.owners.get(opener)).cloned() {
                self.owners.entry(page.id.clone()).or_insert(owner);
            }
        }
        self.pinned
            .retain(|id| pages.iter().any(|page| page.id == *id));
        let owners = &self.owners;
        self.shown.retain(|owner, id| owners.get(id) == Some(owner));
    }

    pub fn pin(&mut self, id: &str, pinned: bool) {
        if pinned {
            self.pinned.insert(id.to_owned());
        } else {
            self.pinned.remove(id);
        }
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.pinned.contains(id)
    }

    pub fn owner(&self, id: &str) -> Option<&str> {
        self.owners.get(id).map(String::as_str)
    }

    /// Give the tab `id` to `workspace`, unless it is of one already.
    pub fn take(&mut self, id: &str, workspace: &str) {
        self.owners
            .entry(id.to_owned())
            .or_insert_with(|| workspace.to_owned());
    }

    /// Give the tab `id` to `workspace`, whatever it was of.
    pub fn give(&mut self, id: &str, workspace: &str) {
        self.owners.insert(id.to_owned(), workspace.to_owned());
    }

    /// Keep that the workspace of the tab `id` shows it.
    pub fn show(&mut self, id: &str) {
        if let Some(owner) = self.owners.get(id) {
            self.shown.insert(owner.clone(), id.to_owned());
        }
    }

    /// The tab that `workspace` shows.
    pub fn shown(&self, workspace: &str) -> Option<&str> {
        self.shown.get(workspace).map(String::as_str)
    }

    /// The tabs of `pages` that are of `workspace`, or of none yet.
    pub fn of<'a>(
        &'a self,
        workspace: &'a str,
        pages: &'a [BrowserTab],
    ) -> impl Iterator<Item = &'a BrowserTab> {
        pages
            .iter()
            .filter(move |page| self.owner(&page.id).is_none_or(|owner| owner == workspace))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: &str, opener: Option<&str>) -> BrowserTab {
        BrowserTab {
            id: id.to_owned(),
            title: String::new(),
            url: String::new(),
            opener: opener.map(str::to_owned),
        }
    }

    #[test]
    fn a_tab_is_of_the_workspace_that_took_it_and_so_is_what_it_opens() {
        let here = std::env::temp_dir().display().to_string();
        let mut tabs = Tabs::default();
        tabs.take("a", &here);
        tabs.take("b", "");
        // A second does not take it over.
        tabs.take("a", "");
        tabs.show("a");
        let pages = [tab("a", None), tab("b", None), tab("c", Some("a"))];
        tabs.follow(&pages);
        assert_eq!(tabs.owner("c"), Some(here.as_str()));
        assert_eq!(tabs.shown(&here), Some("a"));
        let of = |workspace: &str| -> Vec<String> {
            tabs.of(workspace, &pages)
                .map(|tab| tab.id.clone())
                .collect()
        };
        assert_eq!(of(&here), ["a", "c"]);
        assert_eq!(of(""), ["b"]);
        tabs.follow(&pages[1..2]);
        assert_eq!((tabs.owner("a"), tabs.shown(&here)), (None, None));
    }

    #[test]
    fn the_tabs_of_a_removed_workspace_are_free() {
        let mut tabs = Tabs::default();
        tabs.take("a", "/nowhere/at/all");
        tabs.follow(&[tab("a", None)]);
        assert_eq!(tabs.owner("a"), None);
    }

    #[test]
    fn what_was_kept_is_read_again() {
        let profile = std::env::temp_dir().join(format!("orcxide-tabs-{}", std::process::id()));
        fs::create_dir_all(&profile).expect("directory");
        let mut tabs = Tabs::default();
        tabs.take("a", "");
        tabs.show("a");
        tabs.keep(&profile).expect("kept");
        assert_eq!(Tabs::read(&profile), tabs);
        fs::remove_dir_all(&profile).expect("remove");
    }
}

#[cfg(test)]
mod front_tests {
    use super::*;

    #[test]
    fn the_profile_a_workspace_shows_is_kept_beside_the_profiles() {
        let root = crate::browser::import::sources::tests::scratch("fronts");
        assert_eq!(front_profile(&root, "/w"), None);
        keep_front_profile(&root, "/w", "profile-1");
        keep_front_profile(&root, "", "default");
        assert_eq!(front_profile(&root, "/w").as_deref(), Some("profile-1"));
        assert_eq!(front_profile(&root, "").as_deref(), Some("default"));
    }
}
