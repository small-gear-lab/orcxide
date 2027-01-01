//! `orcxide browser extension list|reload`: the extensions that the browser profiles hold.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6: `src/cli/specs/browser-extension.ts`
//! and `src/cli/browser/browser-extension.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::super::{Call, Failure, Reply, SPEC, Spec};
use super::{failed, reply};
use crate::browser::extensions::{self, Extension, Source};
use crate::browser::profiles::{self, DEFAULT};
use crate::browser::{profile_directory, profile_roots};
use crate::config::Config;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "browser extension list",
        summary: "List installed browser extensions and their enabled state",
        usage: "browser extension list [--profile <id>] [--json]",
        flags: "profile",
        notes: &["Defaults to the default browser profile."],
        run: list,
        ..SPEC
    },
    Spec {
        path: "browser extension reload",
        summary: "Reload an installed unpacked browser extension",
        usage: "browser extension reload (<extension-id> | --path <folder>) [--json]",
        flags: "extension-id path",
        positional: &["extension-id"],
        notes: &[
            "--path selects an already installed unpacked source folder; it never installs one.",
            "Like the reload button of the settings, this restarts the extension in every profile where it is enabled.",
        ],
        run: reload,
        ..SPEC
    },
];

const fn source(of: &Extension) -> &'static str {
    match of.source {
        Source::Webstore => "webstore",
        Source::Unpacked => "unpacked",
    }
}

fn listed(directory: &Path) -> Reply {
    let found = extensions::list(directory);
    let lines: Vec<String> = found
        .iter()
        .map(|extension| {
            let enabled = if extension.enabled {
                "enabled"
            } else {
                "disabled"
            };
            format!(
                "{}\t{}\t{}\t{enabled}\t{}\t{}",
                extension.id,
                extension.name,
                extension.version,
                source(extension),
                extension.path.display()
            )
        })
        .collect();
    let text = if lines.is_empty() {
        "No browser extensions installed.".to_owned()
    } else {
        lines.join("\n")
    };
    reply(json!({ "extensions": found }), text)
}

/// The directory of every profile, and the program of the settings.
fn directories() -> Result<Vec<(String, PathBuf)>, Failure> {
    let program = Config::load().map_err(failed)?.browser.program;
    let (root, old) = profile_roots(program.as_deref()).map_err(failed)?;
    profiles::list(&root, &old)
        .into_iter()
        .map(|profile| {
            let directory = profile_directory(Some(&profile.id), program.as_deref());
            Ok((profile.id, directory.map_err(failed)?))
        })
        .collect()
}

fn list(call: &Call) -> Result<Reply, Failure> {
    let config = Config::load().map_err(failed)?.browser;
    let id = call
        .optional("profile")
        .map(str::to_owned)
        .or(config.profile)
        .unwrap_or_else(|| DEFAULT.to_owned());
    let directory = directories()?
        .into_iter()
        .find_map(|(profile, directory)| (profile == id).then_some(directory))
        .ok_or_else(|| failed(format!("There is no browser profile {id}")))?;
    Ok(listed(&directory))
}

/// Read the extension again in every profile that has it enabled.
fn reloaded(
    profiles: &[(String, PathBuf)],
    id: Option<&str>,
    path: Option<&Path>,
) -> Result<Reply, Failure> {
    if id.is_some() == path.is_some() {
        return Err(Failure::argument(
            "Pass an extension id or --path, and not both",
        ));
    }
    let wanted = path.map(|path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()));
    let mut found = None;
    let mut holders = Vec::new();
    for (_, directory) in profiles {
        for extension in extensions::list(directory) {
            let meant = id.is_some_and(|id| extension.id == id)
                || wanted
                    .as_ref()
                    .is_some_and(|wanted| extension.path == *wanted);
            if meant && extension.source == Source::Unpacked {
                found = Some(extension.id.clone());
                if extension.enabled {
                    holders.push((directory, extension.id));
                }
            }
        }
    }
    let found = found.ok_or_else(|| {
        failed("No unpacked extension of that id or folder is installed".to_owned())
    })?;
    for (directory, id) in holders {
        extensions::reload(directory, &id).map_err(failed)?;
    }
    Ok(reply(
        json!({ "extensionId": found }),
        format!("Reloaded extension {found} across all profiles where it is enabled."),
    ))
}

fn reload(call: &Call) -> Result<Reply, Failure> {
    let path = call.optional("path").map(Path::new);
    reloaded(&directories()?, call.optional("extension-id"), path)
}

#[cfg(test)]
mod tests {
    use super::{listed, reloaded};
    use crate::browser::extensions;

    #[test]
    fn an_unpacked_extension_is_listed_and_read_again() {
        let root =
            std::env::temp_dir().join(format!("orcxide-extension-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("source");
        std::fs::create_dir_all(&folder).expect("folder");
        let manifest = |version: &str| {
            let text = format!(r#"{{"manifest_version":3,"name":"Helper","version":"{version}"}}"#);
            std::fs::write(folder.join("manifest.json"), text).expect("manifest");
        };
        manifest("1.0");
        let profile = root.join("profile");
        let loaded = extensions::load_unpacked(&profile, &folder).expect("loaded");
        let said = listed(&profile);
        assert!(
            said.text.contains("\tHelper\t1.0\tenabled\tunpacked\t"),
            "{}",
            said.text
        );

        manifest("2.0");
        let profiles = vec![("default".to_owned(), profile.clone())];
        assert!(reloaded(&profiles, None, None).is_err());
        assert!(reloaded(&profiles, Some("nothing"), None).is_err());
        assert!(reloaded(&profiles, None, Some(&folder)).is_ok());
        let held = extensions::list(&profile).remove(0);
        assert_eq!(
            (held.id, held.version.as_str(), held.reloaded),
            (loaded.id, "2.0", 1)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
