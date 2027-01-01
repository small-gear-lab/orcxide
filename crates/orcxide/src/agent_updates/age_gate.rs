// The note about the age settings of npm follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/agent-cli-update/agent-cli-npm-age-gate.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The age settings of npm (`min-release-age`, `before`) refuse releases that are newer than they allow, so that an
//! update through npm fails on a new one. Which setting did it is said beside what the update printed.

use std::process::Command;

use super::{Host, plain, run};
use crate::i18n::trf;

/// The package that npm refused for its date.
fn refused(output: &str) -> Option<String> {
    plain(output).lines().find_map(|line| {
        let line = line.trim_start();
        let line = line
            .strip_prefix("npm error ")
            .or_else(|| line.strip_prefix("npm ERR! "))
            .unwrap_or(line);
        let rest = line.strip_prefix("notarget No matching version found for ")?;
        let (wanted, _) = rest.split_once(" with a date before ")?;
        // The `@` of a scope is at the start; the one before the version is not.
        let at = wanted.rfind('@').filter(|at| *at > 0)?;
        Some(wanted[..at].to_owned())
    })
}

/// The day of `before`, which npm prints as `Thu Jan 01 2026 …`, or as it was set.
fn day(before: &str) -> Option<String> {
    let parsed = before
        .get(..10)
        .and_then(|day| day.parse::<jiff::civil::Date>().ok())
        .or_else(|| {
            let words: Vec<&str> = before.split_whitespace().take(4).collect();
            jiff::civil::Date::strptime("%a %b %d %Y", words.join(" ")).ok()
        });
    parsed.map(|date| date.to_string())
}

/// Only single keys are read: `npm config list` can print the tokens of registries.
fn setting(host: &Host, key: &str) -> Option<String> {
    // `run` gives it the search path, which also finds `npm`.
    let ran = run(
        Command::new("npm").args(["config", "get", key]),
        host,
        CONFIG_READ,
    )
    .ok()
    .filter(|ran| ran.code == Some(0))?;
    let value = ran.output.trim();
    // npm 11 prints an unset key as null, npm 10 as undefined.
    (!matches!(value, "" | "null" | "undefined")).then(|| value.to_owned())
}

const CONFIG_READ: std::time::Duration = std::time::Duration::from_secs(5);

/// What to say under an update of `product` by `command` that printed `output`, when npm refused a release for its
/// date and names the setting that did.
pub fn note(host: &Host, product: &str, command: &str, output: &str) -> Option<String> {
    let package = refused(output)?;
    let days = setting(host, "min-release-age")
        .filter(|days| days.parse::<f64>().is_ok_and(|days| days > 0.0))
        .map(|days| format!("min-release-age={days}"));
    let before = setting(host, "before")
        .and_then(|before| day(&before))
        .map(|day| format!("before={day}"));
    let settings: Vec<String> = [days, before].into_iter().flatten().collect();
    if settings.is_empty() {
        return None;
    }
    let settings = settings.join(", ");
    // A package that the command did not ask for is one that it needs.
    let asked = command.starts_with("npm ")
        && !command.split_whitespace().any(|word| {
            word.strip_prefix(&package)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('@'))
        });
    Some(if asked {
        trf(
            "Your npm config sets {}, which keeps npm from installing releases that are too new, and a package needed to update {} ({}) is. To update now, change that setting.",
            &[&settings, product, &package],
        )
    } else {
        trf(
            "Your npm config sets {}, which keeps npm from installing releases that are too new, and the latest {} release is. To update now, change that setting.",
            &[&settings, product],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_that_npm_refused_for_its_date_and_the_day_are_read() {
        let output = "npm error code ETARGET\nnpm error notarget No matching version found for @openai/codex@1.2.3 with a date before 1/1/2026.";
        assert_eq!(refused(output).as_deref(), Some("@openai/codex"));
        assert_eq!(
            refused("npm error notarget No matching version found for a@1."),
            None
        );
        assert_eq!(day("2026-03-04").as_deref(), Some("2026-03-04"));
        assert_eq!(
            day("Wed Mar 04 2026 00:00:00 GMT+0000").as_deref(),
            Some("2026-03-04")
        );
        assert_eq!(day("soon"), None);
    }
}
