// Keeping one connection for a host, testing it and the remembered connections follow Orca
// (https://github.com/stablyai/orca), commit 482c3f76: src/main/ssh/connection.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One connection for each host (`ControlMaster` of OpenSSH), which everything that asks the host goes through.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::askpass::Askpass;
use crate::i18n::tr;
use crate::remotes::{Reach, clean};

/// The options that make `ssh` use the connection whose socket is in `directory`, when there is one; nothing when
/// `ssh` could not take the path of the directory as it is.
pub fn shared(directory: &Path) -> Vec<String> {
    let plain = directory
        .to_str()
        // A socket has a short path, and `ssh` adds some 60 bytes to the directory.
        .filter(|path| path.len() < 45 && !path.contains([' ', '"', '\'', '%', '\\']));
    plain.map_or_else(Vec::new, |path| {
        vec![
            "-o".to_owned(),
            format!("ControlPath={path}/%C"),
            "-o".to_owned(),
            "ControlPersist=600".to_owned(),
        ]
    })
}

/// Run `ssh`, which may ask the window, and say what it said when it fails.
///
/// The connection that stays behind keeps the pipes it was given, so they are not read to their end.
fn run(mut command: Command) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("ssh: {error}"))?;
    let (send, said) = mpsc::channel();
    if let Some(mut errors) = child.stderr.take() {
        thread::spawn(move || {
            let mut buffer = [0; 1024];
            while let Ok(read @ 1..) = errors.read(&mut buffer) {
                if send.send(buffer[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    let status = child.wait().map_err(|error| format!("ssh: {error}"))?;
    if status.success() {
        return Ok(());
    }
    let mut text = Vec::new();
    while let Ok(more) = said.recv_timeout(Duration::from_millis(200)) {
        text.extend(more);
    }
    let text = String::from_utf8_lossy(&text);
    let last = text.lines().rev().map(str::trim).find(|l| !l.is_empty());
    Err(clean(last.unwrap_or_else(|| tr("ssh failed"))))
}

fn command(ssh: &Path, first: &[&str], reach: &Reach, last: &[&str]) -> Command {
    let mut command = Command::new(ssh);
    command
        .args(first)
        .args(&reach.options)
        .args(["--", &reach.destination])
        .args(last);
    command
}

/// Make the connection that stays.
///
/// # Errors
///
/// When `ssh` fails, with what it said last.
pub fn connect(
    reach: &Reach,
    ssh: &Path,
    askpass: Option<&Askpass>,
    attempt: u64,
) -> Result<(), String> {
    let first = ["-o", "ControlMaster=auto", "-o", "ConnectTimeout=30"];
    let mut command = command(ssh, &first, reach, &["true"]);
    if let Some(askpass) = askpass {
        askpass.prepare(&mut command, attempt);
    }
    run(command)
}

/// Log in once, past the connection that may stay, to see that it works.
///
/// # Errors
///
/// As [`connect`].
pub fn test(
    reach: &Reach,
    ssh: &Path,
    askpass: Option<&Askpass>,
    attempt: u64,
) -> Result<(), String> {
    // The first value given of an option counts.
    let first = ["-o", "ControlPath=none", "-o", "ConnectTimeout=30"];
    let mut command = command(ssh, &first, reach, &["true"]);
    if let Some(askpass) = askpass {
        askpass.prepare(&mut command, attempt);
    }
    run(command)
}

/// Whether the connection that stays is there.
pub fn connected(reach: &Reach, ssh: &Path) -> bool {
    run(command(ssh, &["-O", "check"], reach, &[])).is_ok()
}

/// Close the connection that stays, with the terminals that go through it.
///
/// # Errors
///
/// As [`connect`].
pub fn disconnect(reach: &Reach, ssh: &Path) -> Result<(), String> {
    run(command(ssh, &["-O", "exit"], reach, &[]))
}

/// The hosts that were connected when the window was last used, to connect them again.
pub fn remembered(file: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn remember(file: &Path, host: &str, connected: bool) -> std::io::Result<()> {
    let mut hosts = remembered(file);
    hosts.retain(|other| other != host);
    if connected {
        hosts.push(host.to_owned());
    }
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::write(file, serde_json::to_vec(&hosts)?)
}

/// What the window keeps to connect with.
#[derive(Debug, Clone)]
pub struct Keeping {
    /// Where the sockets of the connections are.
    pub directory: PathBuf,
    /// The file of the connected hosts.
    pub remembered: PathBuf,
    pub askpass: Askpass,
}
