// The commands follow Orca (https://github.com/stablyai/orca), commit 2f0351315a:
//   src/cli/specs/browser-cookie-import.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `browser cookie sources`, `import` and `refresh`: what the other browsers of this computer offer, and asking the
//! person, in the window, to bring their cookies over.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::automations::Store;
use crate::browser::import::asked::{self, Request, WAITS, Wanted};
use crate::browser::import::{sites, sources};
use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec};

/// What the window answers a command with: in English, as all that the command line says.
pub mod said {
    pub const DENIED: &str = "The person did not allow it";
    pub const NO_PROFILES: &str = "there are no profiles";
    pub const NO_PROFILE: &str = "there is no profile";
    pub const NOTHING_IMPORTED: &str =
        "nothing was imported into this profile that could be refreshed";
    pub const NO_SOURCE: &str = "the browser to import from is not there";

    pub fn unknown_profile(wanted: &str) -> String {
        format!("there is no profile {wanted}")
    }

    pub fn imported(cookies: usize) -> String {
        format!("Imported {cookies} cookies")
    }

    pub fn refreshed(sites: usize) -> String {
        format!("Refreshed {sites} sites")
    }
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "browser cookie sources",
        aliases: &["cookie sources"],
        summary: "List installed browsers and profiles available for cookie import",
        usage: "browser cookie sources [--json]",
        run: sources,
        ..SPEC
    },
    Spec {
        path: "browser cookie import",
        aliases: &["cookie import"],
        summary: "Import site cookies from another browser into an orcxide profile",
        usage: "browser cookie import --from <family> [--browser-profile <dir>] --domain <site> [--domain <site>...] [--profile <id> | --page <id>] [--worktree <selector>] [--json]",
        flags: "from browser-profile domain profile page worktree",
        notes: &[
            "Agents must pass at least one --domain (up to 10 sites) and wait for the person to approve the request in the window of orcxide.",
        ],
        run: import,
        ..SPEC
    },
    Spec {
        path: "browser cookie refresh",
        aliases: &["cookie refresh"],
        summary: "Refresh previously imported site cookies from their source browser",
        usage: "browser cookie refresh [--profile <id> | --page <id>] [--include-changed] [--worktree <selector>] [--json]",
        flags: "profile page include-changed worktree",
        switches: "include-changed",
        notes: &[
            "Sites changed in orcxide are kept unless --include-changed is passed. Agent requests wait for the person to approve in the window.",
        ],
        run: refresh,
        ..SPEC
    },
];

fn found() -> Result<Vec<sources::Browser>, Failure> {
    let places = sources::Places::of_environment()
        .ok_or_else(|| Failure::runtime("there is no home directory"))?;
    Ok(sources::detect(&places))
}

fn sources(_: &Call) -> Result<Reply, Failure> {
    let browsers = found()?;
    let lines: Vec<String> = browsers
        .iter()
        .flat_map(|browser| {
            browser.profiles.iter().map(move |profile| {
                format!(
                    "{}  {}  {}",
                    browser.family, profile.directory, profile.name
                )
            })
        })
        .collect();
    let listed: Vec<Value> = browsers
        .iter()
        .map(|browser| {
            let profiles: Vec<Value> = browser
                .profiles
                .iter()
                .map(|p| json!({ "directory": p.directory, "name": p.name }))
                .collect();
            json!({ "family": browser.family, "label": browser.label, "profiles": profiles })
        })
        .collect();
    let text = if lines.is_empty() {
        "No supported browsers found on this device.".to_owned()
    } else {
        lines.join("\n")
    };
    Ok(Reply {
        result: json!({ "browsers": listed }),
        text,
    })
}

/// The sites that `--domain` names, as registrable domains.
fn wanted_sites(named: &[&str]) -> Result<Vec<String>, Failure> {
    let mut found: Vec<String> = Vec::new();
    for one in named {
        let site = sites::site(&one.trim().to_ascii_lowercase())
            .ok_or_else(|| Failure::argument(format!("{one} names no site")))?;
        if !found.contains(&site) {
            found.push(site);
        }
    }
    if found.is_empty() {
        return Err(Failure::argument("Missing required --domain".to_owned()));
    }
    if found.len() > asked::MOST {
        return Err(Failure::argument(format!(
            "At most {} sites can be asked for at once",
            asked::MOST
        )));
    }
    Ok(found)
}

fn import(call: &Call) -> Result<Reply, Failure> {
    let family = call.required("from")?.to_owned();
    let sites = wanted_sites(&call.all("domain"))?;
    let directory = call.optional("browser-profile").map(str::to_owned);
    let browsers = found()?;
    let known = browsers.iter().find(|browser| browser.family == family);
    let known = known.is_some_and(|browser| {
        directory
            .as_deref()
            .is_none_or(|directory| browser.profile(directory).is_some())
    });
    if !known {
        return Err(Failure::argument(
            "There is no such browser or profile: `browser cookie sources` lists them".to_owned(),
        ));
    }
    let wanted = Wanted::Import {
        family,
        directory,
        sites,
    };
    waited(call, wanted)
}

fn refresh(call: &Call) -> Result<Reply, Failure> {
    let include_changed = call.has("include-changed");
    waited(call, Wanted::Refresh { include_changed })
}

/// The profile of `--profile`, or that of the tab of `--page`.
fn profile_of(call: &Call) -> Result<Option<String>, Failure> {
    match (call.optional("profile"), call.optional("page")) {
        (Some(_), Some(_)) => Err(Failure::argument(
            "Pass --profile or --page, not both.".to_owned(),
        )),
        (None, Some(_)) => Ok(Some(super::profile::id_of(&super::places(call)?.0))),
        (named, None) => Ok(named.map(str::to_owned)),
    }
}

/// Ask the window, and wait until it says what came of it.
fn waited(call: &Call, wanted: Wanted) -> Result<Reply, Failure> {
    let store = crate::cli::automation::store().map_err(Failure::runtime)?;
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Failure::runtime)?;
    let request = Request {
        id: format!("{}-{}", since.as_nanos(), std::process::id()),
        wanted,
        profile: profile_of(call)?,
        at: i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
        answer: None,
    };
    wait_for(&store, request, Duration::from_secs(WAITS.unsigned_abs()))
}

fn wait_for(store: &Store, request: Request, longest: Duration) -> Result<Reply, Failure> {
    let id = request.id.clone();
    asked::ask(store, request).map_err(Failure::runtime)?;
    let started = Instant::now();
    loop {
        if let Some(answer) = asked::answered(store, &id) {
            asked::forget(store, &id);
            return if answer.done {
                Ok(Reply {
                    result: json!({ "message": answer.said }),
                    text: answer.said,
                })
            } else {
                Err(Failure::new("runtime_error", answer.said))
            };
        }
        if started.elapsed() >= longest {
            asked::forget(store, &id);
            return Err(Failure::new(
                "runtime_timeout",
                "Nobody answered in the window of orcxide, which has to be open",
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_become_sites_and_are_limited() {
        let sites = wanted_sites(&["WWW.Example.com", ".example.com", "docs.rs"]);
        assert!(sites.is_ok_and(|sites| sites == ["example.com", "docs.rs"]));
        assert!(wanted_sites(&[]).is_err());
        let many: Vec<String> = (0..11).map(|n| format!("site{n}.com")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(wanted_sites(&many).is_err());
    }
}
