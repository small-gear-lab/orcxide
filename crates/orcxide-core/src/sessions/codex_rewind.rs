// Taking a thread of Codex back to before one of its turns is ported from Orca
// (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/main/codex/structured/threads/codex-structured-rewind.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An app server of Codex of our own loads the thread and replaces its history with what came before the turn. The
//! files of the workspace are not touched, and what was said stays in the older rollout.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::rate_limits::codex::{Server, Told, answer};

/// The server reads the whole thread when it loads it.
const ANSWERS_WITHIN: Duration = Duration::from_secs(60);

/// Why a thread was left as it was, or may have been.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexRewindError {
    /// An older thread, whose history Codex cannot take back.
    NotPaginated,
    /// This Codex cannot take a history back at all.
    Unsupported,
    /// Codex refused.
    Refused(String),
    /// Codex could not be asked, or did not answer.
    Failed(String),
}

struct Client {
    input: ChildStdin,
    lines: Receiver<String>,
    asked: u64,
}

impl Client {
    fn send(&mut self, message: &Value) -> Result<(), CodexRewindError> {
        writeln!(self.input, "{message}").map_err(|e| CodexRewindError::Failed(e.to_string()))
    }

    fn ask(&mut self, method: &str, params: &Value) -> Result<Value, CodexRewindError> {
        self.asked += 1;
        self.send(
            &json!({"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params}),
        )?;
        match answer(&self.lines, self.asked, ANSWERS_WITHIN) {
            Told::Result(result) => Ok(result),
            Told::Refused(why) if why.contains("only supports paginated threads") => {
                Err(CodexRewindError::NotPaginated)
            }
            // What a server says to a method it does not have.
            Told::Refused(why)
                if why.contains("unknown variant") || why.contains("ethod not found") =>
            {
                Err(CodexRewindError::Unsupported)
            }
            Told::Refused(why) => Err(CodexRewindError::Refused(why)),
            Told::Silent => Err(CodexRewindError::Failed("RPC timeout".to_owned())),
            Told::Ended => Err(CodexRewindError::Failed(
                "Codex RPC process exited".to_owned(),
            )),
        }
    }
}

/// Take the thread `thread` of the Codex of `home` back to before the turn `turn`.
///
/// # Errors
/// Why it was not done.
pub fn rewind_codex(
    codex: &[String],
    environment: &[(String, String)],
    home: &Path,
    thread: &str,
    turn: &str,
) -> Result<(), CodexRewindError> {
    let failed = |e: std::io::Error| CodexRewindError::Failed(e.to_string());
    let (program, before) = codex
        .split_first()
        .ok_or_else(|| CodexRewindError::Failed("Codex CLI not found".to_owned()))?;
    let mut server = Server(
        Command::new(program)
            .args(before)
            .arg("app-server")
            .envs(environment.iter().map(|(n, v)| (n, v)))
            .env("CODEX_HOME", home)
            .current_dir(home)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failed)?,
    );
    let gone = || CodexRewindError::Failed("Codex RPC process exited".to_owned());
    let input = server.0.stdin.take().ok_or_else(gone)?;
    let output = server.0.stdout.take().ok_or_else(gone)?;
    let (sender, lines) = channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut client = Client {
        input,
        lines,
        asked: 0,
    };
    client.ask(
        "initialize",
        &json!({"clientInfo": {"name": "orcxide", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi": true}}),
    )?;
    client.send(&json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))?;
    let loaded = client.ask(
        "thread/resume",
        &json!({"threadId": thread, "excludeTurns": true}),
    )?;
    if loaded["thread"]["historyMode"] == "legacy" {
        return Err(CodexRewindError::NotPaginated);
    }
    let reverted = client.ask(
        "thread/revert",
        &json!({"threadId": thread, "beforeTurnId": turn}),
    )?;
    if reverted["thread"]["id"] != thread {
        return Err(CodexRewindError::Refused("foreign thread".to_owned()));
    }
    // With its input closed it ends by itself, once what it writes is written.
    drop(client);
    let until = Instant::now() + Duration::from_secs(5);
    while matches!(server.0.try_wait(), Ok(None)) && Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
