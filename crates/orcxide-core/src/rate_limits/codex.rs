//! The usage of a Codex account, asked of `codex app-server`, which signs in with the account's own login.
//! orcxide reads no token of Codex.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit f1b336028, in `src/main/rate-limits/providers/codex/`:
//! `codex-fetcher.ts`, `codex-auth-presence.ts`, `codex-rpc-rate-limit-probe.ts`, `codex-rpc-rate-limit-mapper.ts`,
//! `codex-rate-limit-window-mapper.ts`, `codex-rate-limit-window-classification.ts`, `codex-credit-balance.ts`,
//! `codex-app-server-spawn.ts`, and `src/main/codex-cli/codex-read-only-app-server-args.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};

use super::{Extra, Failure, Reading, Status, percent};
use crate::limits::Limit;

const STARTS_WITHIN: Duration = Duration::from_secs(30);
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// Nothing is installed for a question in the background.
const NO_INSTALL: [(&str, &str); 5] = [
    ("MISE_OFFLINE", "1"),
    ("MISE_AUTO_INSTALL", "0"),
    ("MISE_EXEC_AUTO_INSTALL", "0"),
    ("MISE_NOT_FOUND_AUTO_INSTALL", "0"),
    ("AQUA_DISABLE_LAZY_INSTALL", "true"),
];

struct Server(Child);

impl Drop for Server {
    /// The server and what it started, as the `codex` of npm is a script that starts another program.
    fn drop(&mut self) {
        if let Some(group) = i32::try_from(self.0.id()).ok().and_then(Pid::from_raw) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.0.wait();
    }
}

enum Told {
    Result(Value),
    Refused(String),
    Silent,
    Ended,
}

/// Wait for the answer to the request `id`; what else is written is not part of it.
fn answer(lines: &Receiver<String>, id: u64, within: Duration) -> Told {
    let deadline = std::time::Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let line = match lines.recv_timeout(left) {
            Ok(line) => line,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Told::Silent,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Told::Ended,
        };
        let mut value: Value = serde_json::from_str(line.trim()).unwrap_or_default();
        if value["id"].as_u64() != Some(id) {
            continue;
        }
        if let Some(message) = value["error"]["message"].as_str() {
            return Told::Refused(message.to_owned());
        }
        return Told::Result(value["result"].take());
    }
}

fn converse(server: &mut Server) -> Option<Told> {
    let mut input = server.0.stdin.take()?;
    let output = server.0.stdout.take()?;
    let (sender, lines) = channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut send = |message: Value| writeln!(input, "{message}").ok();
    send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"clientInfo": {"name": "orcxide", "version": env!("CARGO_PKG_VERSION")}}}))?;
    let started = answer(&lines, 1, STARTS_WITHIN);
    if !matches!(started, Told::Result(_)) {
        return Some(started);
    }
    send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))?;
    send(json!({"jsonrpc": "2.0", "id": 2, "method": "account/rateLimits/read", "params": {}}))?;
    Some(answer(&lines, 2, ANSWERS_WITHIN))
}

/// A window of `rateLimits`, and how long it says it is.
fn window(value: &Value, minutes: u64) -> Option<Limit> {
    Some(Limit {
        minutes,
        used_percent: percent(value["usedPercent"].as_f64()?),
        resets: value["resetsAt"].as_u64().filter(|at| *at > 0),
    })
}

/// Which of the two windows is that of five hours and which that of the week. They are told apart by their length,
/// which older servers get wrong by a minute; a window without one has the place it is written in.
fn classify(limits: &Value) -> (Option<Limit>, Option<Limit>) {
    let used = |key: &str| {
        Some(&limits[key]).filter(|w| w["usedPercent"].is_f64() || w["usedPercent"].is_u64())
    };
    let (primary, secondary) = (used("primary"), used("secondary"));
    let is = |w: &Value, minutes: u64| {
        w["windowDurationMins"]
            .as_u64()
            .is_some_and(|d| d.abs_diff(minutes) <= 1)
    };
    let unknown = |w: &&Value| !is(w, 300) && !is(w, 10080) && !w["windowDurationMins"].is_u64();
    let both = [primary, secondary];
    let session = both
        .into_iter()
        .flatten()
        .find(|w| is(w, 300))
        .or_else(|| primary.filter(unknown));
    let weekly = both
        .into_iter()
        .flatten()
        .find(|w| is(w, 10080))
        .or_else(|| secondary.filter(unknown));
    (
        session.and_then(|w| window(w, 300)),
        weekly.and_then(|w| window(w, 10080)),
    )
}

fn credits(value: &Value) -> Option<Extra> {
    let unlimited = value["unlimited"] == true;
    let has = value["hasCredits"] == true;
    if !has && !unlimited {
        return None;
    }
    let balance = value["balance"]
        .as_f64()
        .or_else(|| value["balance"].as_str()?.trim().parse().ok())
        .filter(|b: &f64| b.is_finite());
    if balance.is_none() && !unlimited {
        return None;
    }
    Some(Extra {
        enabled: true,
        balance: Some(balance.unwrap_or_default().max(0.0)),
        unlimited,
        ..Extra::default()
    })
}

fn reading(result: &Value, now: u64) -> Reading {
    let limits = &result["rateLimits"];
    let (session, weekly) = classify(limits);
    // A seat with only a cap on what it spends.
    let monthly = if session.is_some() || weekly.is_some() {
        None
    } else {
        limits["individualLimit"]["remainingPercent"]
            .as_f64()
            .map(|remaining| Limit {
                minutes: 30 * 24 * 60,
                used_percent: percent(100.0 - remaining),
                resets: limits["individualLimit"]["resetsAt"].as_u64(),
            })
    };
    Reading {
        status: Status::Ok,
        session,
        weekly,
        monthly,
        extra: credits(&limits["credits"]),
        plan: limits["planType"].as_str().map(str::to_owned),
        reset_credits: result["rateLimitResetCredits"]["availableCount"].as_u64(),
        updated: now,
        ..Reading::default()
    }
}

/// Ask `codex` how much of the limits of the account in `directory` is used.
#[must_use]
pub fn read(codex: &[&str], directory: &Path, now: u64) -> Reading {
    // Not started for someone who never signed in.
    if !directory.join("auth.json").exists() {
        return Reading::failed(
            Status::Unavailable,
            Failure::MissingCredentials,
            "Codex not signed in",
            now,
        );
    }
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    let missing = || {
        Reading::failed(
            Status::Unavailable,
            Failure::CliUnavailable,
            "Codex CLI not found",
            now,
        )
    };
    let Some((program, before)) = codex.split_first() else {
        return missing();
    };
    let started = Command::new(program)
        .args(before)
        .args(["-c", "approval_policy=on-request"])
        .args(["-c", "features.plugins=false", "app-server"])
        .env("CODEX_HOME", directory)
        .envs(NO_INSTALL)
        // A folder that stays, and that holds no project.
        .current_dir(directory)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut server = match started {
        Ok(child) => Server(child),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return missing(),
        Err(error) => return failed(Failure::UsageUnavailable, &error.to_string()),
    };
    match converse(&mut server) {
        Some(Told::Result(result)) => reading(&result, now),
        // An account with an API key has no limits of a plan.
        Some(Told::Refused(message)) if message.contains("chatgpt authentication required") => {
            Reading::failed(
                Status::Unavailable,
                Failure::UsageUnavailable,
                "API key authentication requires a ChatGPT account for usage",
                now,
            )
        }
        Some(Told::Refused(message)) => failed(Failure::UsageUnavailable, &message),
        Some(Told::Silent) => failed(Failure::Network, "RPC timeout"),
        Some(Told::Ended) | None => failed(Failure::UsageUnavailable, "Codex RPC process exited"),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// A stand-in for the app server that keeps what it is told and answers with invented figures.
    const SERVER: &str = r#"
printf '%s %s\n' "$CODEX_HOME" "$*" > "$CODEX_HOME/started"
read -r first; echo "$first" > "$CODEX_HOME/told"
echo 'not part of it'
echo '{"id":1,"result":{}}'
read -r second; read -r third; echo "$third" >> "$CODEX_HOME/told"
cat "$CODEX_HOME/answer"
"#;

    fn ask(name: &str, answer: &str) -> (Reading, String) {
        let root =
            std::env::temp_dir().join(format!("orcxide-codex-{name}-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        fs::write(root.join("auth.json"), "{}").expect("write");
        fs::write(root.join("answer"), format!("{answer}\n")).expect("write");
        fs::write(root.join("server.sh"), SERVER).expect("write");
        let script = root.join("server.sh").display().to_string();
        let found = read(&["sh", &script], &root, 7);
        let told = fs::read_to_string(root.join("told")).unwrap_or_default()
            + &fs::read_to_string(root.join("started")).unwrap_or_default();
        let _ = fs::remove_dir_all(&root);
        (found, told)
    }

    #[test]
    fn the_app_server_is_asked() {
        let (found, told) = ask(
            "asked",
            r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":3,"windowDurationMins":10079,"resetsAt":50},"secondary":{"usedPercent":60,"windowDurationMins":300},"credits":{"hasCredits":true,"balance":"12"},"planType":"plus"},"rateLimitResetCredits":{"availableCount":2}}}"#,
        );
        assert!(told.contains("\"account/rateLimits/read\""));
        assert!(
            told.contains("-c approval_policy=on-request -c features.plugins=false app-server")
        );
        // The windows are told apart by their length, whatever their places.
        assert!(
            found
                .session
                .is_some_and(|w| (w.used_percent - 60.0).abs() < f64::EPSILON)
        );
        assert_eq!(found.weekly.and_then(|w| w.resets), Some(50));
        assert_eq!(
            (found.plan.as_deref(), found.reset_credits),
            (Some("plus"), Some(2))
        );
        assert_eq!(found.extra.and_then(|e| e.balance), Some(12.0));
    }

    #[test]
    fn failures_are_told() {
        let (found, _) = ask(
            "refused",
            r#"{"id":2,"error":{"message":"chatgpt authentication required to read rate limits"}}"#,
        );
        assert_eq!(
            (found.status, found.failure),
            (Status::Unavailable, Some(Failure::UsageUnavailable))
        );
        let (found, _) = ask("gone", "");
        assert_eq!(found.error.as_deref(), Some("Codex RPC process exited"));
        let nobody = read(&["sh"], Path::new("/nonexistent-orcxide"), 0);
        assert_eq!(nobody.failure, Some(Failure::MissingCredentials));
    }
}
