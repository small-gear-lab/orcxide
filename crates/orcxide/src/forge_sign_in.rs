// What Settings keeps of Bitbucket and Gitea follows Orca (https://github.com/stablyai/orca), commit 2f0351315a:
//   src/main/bitbucket/credential-connection.ts
//   src/main/bitbucket/credential-store.ts
//   src/shared/bitbucket/bitbucket-credentials.ts
//   src/renderer/src/components/integrations/source-control/GiteaServerUrlForm.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The sign-in of Bitbucket and the address of a Gitea server that were typed into the window.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use orcxide_core::SecretTools;

pub const BITBUCKET_API: &str = "https://api.bitbucket.org/2.0";

/// What the file says of Bitbucket. The token is only in the keyring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bitbucket {
    /// An access token; else an Atlassian email and an API token.
    pub access_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Where the API is, when it is not that of bitbucket.org.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Who the token belonged to when it was checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

impl Bitbucket {
    fn api(&self) -> &str {
        self.base_url.as_deref().unwrap_or(BITBUCKET_API)
    }

    /// The `Authorization` that asks with `token`.
    #[must_use]
    pub fn authorization(&self, token: &str) -> String {
        match &self.email {
            Some(email) if !self.access_token => crate::github::forges::basic(email, token),
            _ => format!("Bearer {token}"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitbucket: Option<Bitbucket>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gitea_url: Option<String>,
}

/// The file beside that of the trackers.
#[must_use]
pub fn file_beside(integrations: &Path) -> PathBuf {
    integrations.with_file_name("forges.json")
}

#[must_use]
pub fn load(file: &Path) -> Stored {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(file: &Path, stored: &Stored) -> io::Result<()> {
    if *stored == Stored::default() {
        return match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)?;
    }
    let part = file.with_extension("part");
    let _ = fs::remove_file(&part);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)?
        .write_all(&serde_json::to_vec(stored)?)?;
    fs::rename(&part, file)
}

/// The keyring entry names the file and the address, so that a token is never given to another one.
fn attributes<'a>(file: &'a Path, api: &'a str) -> [(&'static str, &'a OsStr); 3] {
    [
        ("integrations", file.as_os_str()),
        ("forge", OsStr::new("bitbucket")),
        ("site", OsStr::new(api)),
    ]
}

/// Keep a sign-in that Bitbucket took: the token in the keyring, the rest in the file. Without a keyring nothing
/// is kept.
///
/// # Errors
///
/// What the keyring or the file system said.
pub fn connect(
    file: &Path,
    tools: &SecretTools,
    sign_in: &Bitbucket,
    token: &str,
) -> Result<(), String> {
    let mut stored = load(file);
    let attributes = attributes(file, sign_in.api());
    tools.store_entry("orcxide Bitbucket token", &attributes, token)?;
    if tools.lookup_entry(&attributes)? != token {
        return Err(tr("the keyring did not give back what it was given").to_owned());
    }
    let left = stored
        .bitbucket
        .replace(sign_in.clone())
        .filter(|before| before.api() != sign_in.api());
    save(file, &stored).map_err(|error| error.to_string())?;
    // The token of an address that was left is of no use any more.
    if let Some(before) = left {
        tools.clear_entry(&self::attributes(file, before.api()))?;
    }
    Ok(())
}

/// Remove the sign-in of Bitbucket. When the keyring cannot be asked to let go of the token, all of it stays.
///
/// # Errors
///
/// What the keyring or the file system said.
pub fn disconnect(file: &Path, tools: &SecretTools) -> Result<(), String> {
    let mut stored = load(file);
    if let Some(sign_in) = stored.bitbucket.take() {
        tools.clear_entry(&attributes(file, sign_in.api()))?;
    }
    save(file, &stored).map_err(|error| error.to_string())
}

/// Keep the address of the Gitea server; none forgets it.
///
/// # Errors
///
/// What the file system said.
pub fn save_gitea_url(file: &Path, url: Option<String>) -> Result<(), String> {
    let mut stored = load(file);
    stored.gitea_url = url;
    save(file, &stored).map_err(|error| error.to_string())
}

/// What was typed as the address of a Gitea server, with `https://` where no scheme is said.
#[must_use]
pub fn gitea_url(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let candidate = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    };
    let (scheme, rest) = candidate.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let fits = matches!(scheme.as_str(), "http" | "https")
        && !authority.is_empty()
        && !authority.contains('@')
        && !candidate
            .chars()
            .any(|c| c.is_whitespace() || c.is_control());
    fits.then(|| {
        let path = path.trim_end_matches('/');
        let slash = if path.is_empty() { "" } else { "/" };
        format!("{scheme}://{}{slash}{path}", authority.to_ascii_lowercase())
    })
}

/// What the kept sign-ins say in the names of the variables, with the token from the keyring.
#[must_use]
pub fn variables(file: &Path, tools: &SecretTools) -> HashMap<String, String> {
    let stored = load(file);
    let mut found = HashMap::new();
    if let Some(url) = stored.gitea_url {
        found.insert("ORCXIDE_GITEA_URL".to_owned(), url);
    }
    if let Some(sign_in) = stored.bitbucket
        && let Ok(token) = tools.lookup_entry(&attributes(file, sign_in.api()))
    {
        let mut put = |name: &str, value: &str| {
            found.insert(name.to_owned(), value.to_owned());
        };
        put("ORCXIDE_BITBUCKET_API_URL", sign_in.api());
        match &sign_in.email {
            Some(email) if !sign_in.access_token => {
                put("ORCXIDE_BITBUCKET_EMAIL", email);
                put("ORCXIDE_BITBUCKET_API_TOKEN", &token);
            }
            _ => put("ORCXIDE_BITBUCKET_ACCESS_TOKEN", &token),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::gitea_url;

    #[test]
    fn a_gitea_address_is_completed_and_one_with_a_password_is_refused() {
        assert_eq!(
            gitea_url(" git.example.org/gitea/ ").as_deref(),
            Some("https://git.example.org/gitea")
        );
        assert_eq!(
            gitea_url("HTTP://Git.example.org:3000").as_deref(),
            Some("http://git.example.org:3000")
        );
        assert_eq!(gitea_url("https://me:secret@git.example.org"), None);
        assert_eq!(gitea_url("ssh://git.example.org"), None);
        assert_eq!(gitea_url(""), None);
    }
}
