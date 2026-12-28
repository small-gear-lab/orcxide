//! The passwords of the browser: saved for each of its profiles, sealed with a key that the keyring of the desktop
//! holds. Only the window reads them: nothing of `orcxide browser` or of an agent asks for one.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/shared/browser/passwords/browser-passwords-types.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod chromium;
pub mod csv;
pub mod key;
pub mod login;
pub mod origin;
pub mod vault;
pub mod watcher;

use serde::{Deserialize, Serialize};

pub use vault::{Failure, Summary, Vaults};

/// A saved login as it is listed: never with its password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    /// `scheme://host[:port]` of the page the login was saved from.
    pub origin: String,
    pub username: String,
    /// Milliseconds since 1970, like the two after it.
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: Option<i64>,
}

/// The host of an origin, as a person reads it.
pub fn host_of(origin: &str) -> &str {
    origin.split_once("://").map_or(origin, |(_, host)| host)
}
