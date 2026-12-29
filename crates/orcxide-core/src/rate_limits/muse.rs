//! The allowance of a Muse subscription, asked of the `muse` command.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/muse/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::Value;

use super::{Failure, Reading, Status, percent, run};
use crate::limits::Limit;

/// The first version with `muse usage`.
const FIRST_WITH_USAGE: [u64; 3] = [1, 4, 13];
/// Nothing is updated, signed in or installed for a question in the background.
const ENV: [(&str, &str); 3] = [
    ("MUSE_NO_AUTO_UPDATE", "1"),
    ("MUSE_LOGIN", "0"),
    ("MUSE_LAUNCHER_INSTALL", "0"),
];

pub struct Ask<'a> {
    /// The `muse` of the `PATH`.
    pub muse: &'a Path,
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let unavailable =
        |failure, error: &str| Reading::failed(Status::Unavailable, failure, error, now);
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    let needs_update = || {
        unavailable(
            Failure::UsageUnavailable,
            "Muse usage needs a newer Muse CLI with the `muse usage` command. Update Muse to show quota.",
        )
    };
    // The launcher of Muse is beside the program of the version that it starts, which is asked without it.
    let launcher = ask
        .muse
        .canonicalize()
        .unwrap_or_else(|_| ask.muse.to_owned());
    let folder = launcher.parent().unwrap_or_else(|| Path::new("/"));
    let version = std::fs::read_to_string(folder.join(".muse-version")).unwrap_or_default();
    let version = version.trim();
    let numbers = numbers(version);
    let mut program = ask.muse.to_owned();
    if let Some(numbers) = numbers {
        if numbers < FIRST_WITH_USAGE {
            return needs_update();
        }
        let binary = folder.join(format!("muse-bin-{version}"));
        if binary.is_file() {
            program = binary;
        }
    }
    let program = program.display().to_string();
    let muse = |args: &[&str], input: &str, seconds| run(&[&program], args, &ENV, input, seconds);
    if numbers.is_none() {
        let help = muse(&["--help"], "", 5).filter(|ran| ran.code == Some(0));
        let Some(help) = help else {
            return failed(
                Failure::UsageUnavailable,
                "Muse usage is unavailable. The Muse CLI did not answer `muse --help`.",
            );
        };
        if !lists_usage(&help.stdout) {
            return needs_update();
        }
    }
    let Some(ran) = muse(&["usage", "--json"], "", 30) else {
        return failed(
            Failure::CliUnavailable,
            "Muse usage is unavailable. The Muse CLI could not be started.",
        );
    };
    let Some(code) = ran.code else {
        return failed(
            Failure::UsageUnavailable,
            "Muse usage is unavailable. The Muse CLI did not answer in time.",
        );
    };
    if code != 0 {
        let said = format!("{}\n{}", ran.stdout, ran.stderr).to_lowercase();
        return if said.contains("not logged in") || said.contains("not signed in") {
            unavailable(
                Failure::MissingCredentials,
                "Muse usage is unavailable. Sign in with `muse login`, then refresh usage.",
            )
        } else {
            failed(
                Failure::Server,
                "Muse usage is unavailable. The Muse allowance request failed.",
            )
        };
    }
    allowance(&ran.stdout, now)
}

/// `1.4.13-R2` as its numbers.
fn numbers(version: &str) -> Option<[u64; 3]> {
    let (version, release) = version.split_once("-R")?;
    release.chars().next().filter(char::is_ascii_digit)?;
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

/// Whether the list of commands of the help has `usage`.
fn lists_usage(help: &str) -> bool {
    help.lines()
        .skip_while(|line| line.trim_end() != "Commands:")
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with(char::is_whitespace))
        .any(|line| line.split_whitespace().next() == Some("usage"))
}

/// A window of the allowance: none when there is none, an error when it is not one.
fn window(value: &Value, minutes: u64) -> Result<Option<Limit>, ()> {
    if value.is_null() {
        return Ok(None);
    }
    let used = value["usedPercent"]
        .as_f64()
        .filter(|used| *used >= 0.0)
        .ok_or(())?;
    let resets = match &value["resetsAtMs"] {
        Value::Null => None,
        at => Some(at.as_u64().filter(|at| *at > 0).ok_or(())? / 1000),
    };
    Ok(Some(Limit {
        minutes,
        used_percent: percent(used),
        resets,
    }))
}

fn allowance(stdout: &str, now: u64) -> Reading {
    let unreadable = || {
        Reading::failed(
            Status::Error,
            Failure::Parse,
            "Muse usage is unavailable. The Muse CLI returned an unrecognized usage response.",
            now,
        )
    };
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return unreadable();
    };
    if value["schemaVersion"] != 1 || value.get("allowance").is_none() {
        return unreadable();
    }
    let allowance = &value["allowance"];
    let none = || {
        let (status, error) = match value["reason"].as_str() {
            Some("api_key") => (
                Status::Unavailable,
                "Muse usage is unavailable. Muse is signed in with an API key, not a subscription.",
            ),
            Some("no_allowance") => (
                Status::Unavailable,
                "Muse usage is unavailable. This account has no Muse subscription allowance.",
            ),
            Some("server_sent_no_usage") => (
                Status::Error,
                "Muse has not reported usage in this window yet. Usage appears after you next use Muse.",
            ),
            _ => (
                Status::Unavailable,
                "Muse usage is unavailable. Muse did not report a subscription allowance.",
            ),
        };
        Reading::failed(status, Failure::UsageUnavailable, error, now)
    };
    if allowance.is_null() {
        return none();
    }
    if !allowance.is_object() {
        return unreadable();
    }
    let (Ok(session), Ok(weekly)) = (
        window(&allowance["window"], 300),
        window(&allowance["weekly"], 10_080),
    ) else {
        return unreadable();
    };
    if session.is_none() && weekly.is_none() {
        return none();
    }
    Reading {
        session,
        weekly,
        plan: allowance["tier"]
            .as_str()
            .filter(|tier| !tier.is_empty())
            .map(str::to_owned),
        updated: now,
        ..Reading::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_muse_that_lists_usage_is_asked_and_an_old_one_is_not() {
        let root = std::env::temp_dir().join(format!("orcxide-limits-muse-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let muse = root.join("muse");
        // A file that this process wrote itself may be "busy" while another test starts a program, so a shell writes
        // it.
        let written = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf %s "$2" > "$1" && chmod 755 "$1""#, "sh"])
            .arg(&muse)
            .arg("#!/bin/sh\ncase \"$1\" in\n--help) printf 'Commands:\\n  usage  Show it\\n';;\n*) echo '{\"schemaVersion\":1,\"allowance\":{\"tier\":\"pro\",\"window\":{\"usedPercent\":12,\"resetsAtMs\":5000000}}}';;\nesac\n")
            .status();
        assert!(written.is_ok_and(|status| status.success()));
        let reading = read(&Ask { muse: &muse }, 100);
        assert_eq!(reading.session.and_then(|s| s.resets), Some(5000));
        assert_eq!(reading.plan.as_deref(), Some("pro"));
        std::fs::write(root.join(".muse-version"), "1.4.12-R1\n").expect("write");
        let old = read(&Ask { muse: &muse }, 100);
        assert_eq!(old.status, Status::Unavailable);
        assert!(old.error.is_some_and(|e| e.contains("newer Muse CLI")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
