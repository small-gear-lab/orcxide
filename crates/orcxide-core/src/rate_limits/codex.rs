//! The usage of a Codex account, asked of `codex app-server`, which signs in with the account's own login. When it
//! cannot tell, the service of Codex is asked with the token of that login, as Orca does.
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

use super::{Extra, Failure, Reading, Status, codex_backend, percent};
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

pub(crate) struct Server(pub(crate) Child);

impl Drop for Server {
    /// The server and what it started, as the `codex` of npm is a script that starts another program.
    fn drop(&mut self) {
        if let Some(group) = i32::try_from(self.0.id()).ok().and_then(Pid::from_raw) {
            let _ = kill_process_group(group, Signal::KILL);
        }
        let _ = self.0.wait();
    }
}

pub(crate) enum Told {
    Result(Value),
    Refused(String),
    Silent,
    Ended,
}

/// Wait for the answer to the request `id`; what else is written is not part of it.
pub(crate) fn answer(lines: &Receiver<String>, id: u64, within: Duration) -> Told {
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

fn converse(server: &mut Server, method: &str, params: &Value) -> Option<Told> {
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
    send(json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}))?;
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
pub(super) fn classify(limits: &Value) -> (Option<Limit>, Option<Limit>) {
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

pub(super) fn credits(value: &Value) -> Option<Extra> {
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

/// The month of a seat that only has a cap on what it spends.
pub(super) fn monthly_cap(remaining: &Value, resets: &Value) -> Option<Limit> {
    Some(Limit {
        minutes: 30 * 24 * 60,
        used_percent: percent(100.0 - remaining.as_f64()?),
        resets: resets.as_u64(),
    })
}

fn reading(result: &Value, now: u64) -> Reading {
    let limits = &result["rateLimits"];
    let (session, weekly) = classify(limits);
    // A seat with only a cap on what it spends.
    let monthly = if session.is_some() || weekly.is_some() {
        None
    } else {
        monthly_cap(
            &limits["individualLimit"]["remainingPercent"],
            &limits["individualLimit"]["resetsAt"],
        )
    };
    let resets = codex_backend::resets(&result["rateLimitResetCredits"]);
    Reading {
        status: Status::Ok,
        session,
        weekly,
        monthly,
        extra: credits(&limits["credits"]),
        plan: limits["planType"].as_str().map(str::to_owned),
        reset_credits: resets.map(|r| r.0),
        reset_expires: resets.and_then(|r| r.1),
        updated: now,
        ..Reading::default()
    }
}

/// The programs and the folder of an account.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    pub codex: &'a [&'a str],
    pub curl: &'a [&'a str],
    pub directory: &'a Path,
    /// An account that was added, whose login the app server may fail to read.
    pub added: bool,
}

enum Unstarted {
    Missing,
    Other(String),
}

/// Start the app server, ask it one thing and stop it.
fn request(ask: &Ask, method: &str, params: &Value) -> Result<Option<Told>, Unstarted> {
    let (program, before) = ask.codex.split_first().ok_or(Unstarted::Missing)?;
    let started = Command::new(program)
        .args(before)
        .args(["-c", "approval_policy=on-request"])
        .args(["-c", "features.plugins=false", "app-server"])
        .env("CODEX_HOME", ask.directory)
        .envs(NO_INSTALL)
        // A folder that stays, and that holds no project.
        .current_dir(ask.directory)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut server = match started {
        Ok(child) => Server(child),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Unstarted::Missing);
        }
        Err(error) => return Err(Unstarted::Other(error.to_string())),
    };
    Ok(converse(&mut server, method, params))
}

/// Whether the app server says that the login cannot be used.
fn is_about_the_login(message: &str) -> bool {
    let message = message.to_lowercase();
    [
        "access token could not be refreshed",
        "authentication session could not be refreshed",
        "refresh token has expired",
        "refresh token expired",
        "refresh token was already used",
        "refresh token already used",
        "refresh token was revoked",
        "refresh token revoked",
        "you have since logged out or signed in to another account",
        "sign in again",
        "please reauthenticate",
        "not logged in",
        "sign in with chatgpt",
        "token data is not available",
        "auth is missing",
        "auth tokens are missing",
        "auth does not expose",
        "chatgpt authentication required",
    ]
    .iter()
    .any(|known| message.contains(known))
}

/// Ask how much of the limits of an account is used: the app server first, and the service when it fails.
#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    // Not started for someone who never signed in.
    if !ask.directory.join("auth.json").exists() {
        return Reading::failed(
            Status::Unavailable,
            Failure::MissingCredentials,
            "Codex not signed in",
            now,
        );
    }
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    let service = || codex_backend::usage(ask.curl, ask.directory, now);
    let failure = match request(ask, "account/rateLimits/read", &json!({})) {
        Ok(Some(Told::Result(result))) => {
            let found = reading(&result, now);
            return codex_backend::supplement(found, ask.curl, ask.directory, now);
        }
        // An account with an API key has no limits of a plan.
        Ok(Some(Told::Refused(message)))
            if message.contains("chatgpt authentication required to read rate limits")
                && !signed_in_with_chatgpt(ask.directory) =>
        {
            return Reading::failed(
                Status::Unavailable,
                Failure::UsageUnavailable,
                "API key authentication requires a ChatGPT account for usage",
                now,
            );
        }
        Ok(Some(Told::Refused(message))) if is_about_the_login(&message) => {
            let refused = failed(Failure::UsageUnavailable, &message);
            let told = ask.added.then(service).flatten();
            return told
                .filter(|t| t.status == Status::Ok || t.retry_at.is_some())
                .unwrap_or(refused);
        }
        Ok(Some(Told::Refused(message))) => failed(Failure::UsageUnavailable, &message),
        Ok(Some(Told::Silent)) => failed(Failure::Network, "RPC timeout"),
        Ok(Some(Told::Ended) | None) => {
            failed(Failure::UsageUnavailable, "Codex RPC process exited")
        }
        Err(Unstarted::Missing) => Reading::failed(
            Status::Unavailable,
            Failure::CliUnavailable,
            "Codex CLI not found",
            now,
        ),
        Err(Unstarted::Other(error)) => failed(Failure::UsageUnavailable, &error),
    };
    service().unwrap_or(failure)
}

/// What became of a reset that was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetOutcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
}

/// Spend one reset of the limits of an account. `key` names the attempt: asked again with it, no second one is spent.
///
/// # Errors
/// What went wrong, in English. Whether the reset was spent may then not be known.
pub fn reset(ask: &Ask, key: &str) -> Result<ResetOutcome, String> {
    if !ask.directory.join("auth.json").exists() {
        return Err("Codex not signed in".to_owned());
    }
    let params = json!({ "idempotencyKey": key });
    let told = match request(ask, "account/rateLimitResetCredit/consume", &params) {
        Ok(told) => told,
        Err(Unstarted::Missing) => return Err("Codex CLI not found".to_owned()),
        Err(Unstarted::Other(error)) => return Err(error),
    };
    match told {
        Some(Told::Result(result)) => match result["outcome"].as_str() {
            Some("reset") => Ok(ResetOutcome::Reset),
            Some("nothingToReset") => Ok(ResetOutcome::NothingToReset),
            Some("noCredit") => Ok(ResetOutcome::NoCredit),
            Some("alreadyRedeemed") => Ok(ResetOutcome::AlreadyRedeemed),
            other => Err(format!(
                "Unknown Codex reset outcome: {}",
                other.unwrap_or("missing")
            )),
        },
        // An older Codex has no such method.
        Some(Told::Refused(message))
            if message.contains("Method not found") || message.contains("unknown variant") =>
        {
            codex_backend::consume(ask.curl, ask.directory, key)
        }
        Some(Told::Refused(message)) => Err(format!("Codex reset failed: {message}")),
        Some(Told::Silent) => Err("Codex reset timed out".to_owned()),
        Some(Told::Ended) | None => Err("Codex RPC process exited".to_owned()),
    }
}

/// An old login of `ChatGPT` also holds a key, and is taken for one of a key; signing in again fixes it.
fn signed_in_with_chatgpt(directory: &Path) -> bool {
    std::fs::read_to_string(directory.join("auth.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .is_some_and(|auth| {
            auth["tokens"]["access_token"].is_string()
                && (auth["auth_mode"].is_null() && auth["OPENAI_API_KEY"].is_null()
                    || auth["auth_mode"] == "chatgpt")
        })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::tests::stand_in;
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
        let found = read(
            &Ask {
                codex: &["sh", &script],
                curl: &["false"],
                directory: &root,
                added: false,
            },
            7,
        );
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
        let nobody = read(
            &Ask {
                codex: &["sh"],
                curl: &["false"],
                directory: Path::new("/nonexistent-orcxide"),
                added: false,
            },
            0,
        );
        assert_eq!(nobody.failure, Some(Failure::MissingCredentials));
    }

    const LOGIN: &str = r#"{"tokens":{"access_token":"made-up-token","account_id":"acc"}}"#;

    /// A home with a made-up login and an app server that answers `answer`.
    fn home(name: &str, answer: &str) -> (std::path::PathBuf, String) {
        let root =
            std::env::temp_dir().join(format!("orcxide-codex-{name}-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        fs::write(root.join("auth.json"), LOGIN).expect("write");
        fs::write(root.join("answer"), format!("{answer}\n")).expect("write");
        fs::write(root.join("server.sh"), SERVER).expect("write");
        let script = root.join("server.sh").display().to_string();
        (root, script)
    }

    #[test]
    fn the_service_is_asked_when_the_app_server_fails() {
        let curl = stand_in(
            "codex-http",
            &[(
                "200",
                r#"{"plan_type":"plus","rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":18000,"reset_at":90}},"rate_limit_reset_credits":{"available_count":1,"credits":[{"status":"available","expires_at":"2026-07-01T00:00:00Z"}]}}"#,
            )],
        );
        let (root, script) = home("http", "");
        let ask = Ask {
            codex: &["sh", &script],
            curl: &curl.curl(),
            directory: &root,
            added: false,
        };
        let found = read(&ask, 7);
        assert_eq!(found.status, Status::Ok);
        assert!(
            found
                .session
                .is_some_and(|w| (w.used_percent - 12.0).abs() < f64::EPSILON)
        );
        assert_eq!(
            (found.reset_credits, found.reset_expires),
            (Some(1), Some(1_782_864_000))
        );
        let asked = curl.asked();
        assert!(asked.contains("https://chatgpt.com/backend-api/wham/usage"));
        assert!(asked.contains("Authorization: Bearer made-up-token"));
        assert!(asked.contains("ChatGPT-Account-Id: acc"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_reset_is_spent_by_the_app_server_and_over_http_for_an_old_one() {
        let curl = stand_in("codex-reset", &[("200", r#"{"code":"no_credit"}"#)]);
        let (root, script) = home("reset", r#"{"id":2,"result":{"outcome":"reset"}}"#);
        let codex = ["sh", &script];
        let ask = Ask {
            codex: &codex,
            curl: &curl.curl(),
            directory: &root,
            added: false,
        };
        assert_eq!(reset(&ask, "key-1"), Ok(ResetOutcome::Reset));
        let told = fs::read_to_string(root.join("told")).expect("told");
        assert!(told.contains("account/rateLimitResetCredit/consume"));
        assert!(told.contains("\"idempotencyKey\":\"key-1\""));
        assert_eq!(curl.asked(), "");
        fs::write(
            root.join("answer"),
            "{\"id\":2,\"error\":{\"message\":\"Method not found\"}}\n",
        )
        .expect("write");
        assert_eq!(reset(&ask, "key-2"), Ok(ResetOutcome::NoCredit));
        assert!(curl.asked().contains(r#"\"redeem_request_id\":\"key-2\""#));
        let _ = fs::remove_dir_all(&root);
    }
}
