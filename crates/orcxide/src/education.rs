//! What the window remembers of its guidance: what was put away and what was already shown. One file beside the
//! registry of projects.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use orcxide_core::Places;
use serde::{Deserialize, Serialize};

/// As Orca, the question is held back the first time a local base is behind, and closing it ends it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BaseSuggestion {
    #[default]
    NeverBehind,
    HeldBack,
    Closed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Education {
    /// The checklist was taken out of the sidebar.
    pub checklist_hidden: bool,
    /// The floating terminal's offer to set orchestration up was put away.
    pub orchestration_card_dismissed_at: Option<u64>,
    /// "Configure usage tracking" was taken out of the status bar.
    pub usage_offer_hidden_at: Option<u64>,
    /// That the hooks of agents are on was said once.
    pub hooks_card_seen: bool,
    /// How far "Keep main up to date?" has come.
    pub base_suggestion: BaseSuggestion,
    /// The browser was opened once.
    pub browser_used: bool,
    /// Whether tours are shown by themselves: decided at the first run that knows of them.
    pub tours_offered: Option<bool>,
    /// The feature tips that were shown, by their names.
    pub tips_seen: BTreeSet<String>,
    /// The tours that were shown, by their names.
    pub tours_seen: BTreeSet<String>,
    /// The pages of "Explore Orcxide" that were visited, by their ids.
    pub feature_tour: BTreeSet<String>,
}

/// The file of the user.
pub fn file_of_user() -> Option<PathBuf> {
    Some(Places::of_user()?.registry.with_file_name("education.json"))
}

/// What the file says; nothing when it is not there or not understood.
pub fn load(file: &Path) -> Education {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save(file: &Path, education: &Education) -> io::Result<()> {
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)?;
    }
    let part = file.with_extension("part");
    fs::write(&part, serde_json::to_vec(education)?)?;
    fs::rename(part, file)
}
