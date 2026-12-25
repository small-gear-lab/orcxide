// Putting the relay on a host, keeping terminals in it and ending them follow Orca
// (https://github.com/stablyai/orca), commit 482c3f76: src/main/ssh.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide-relay` on an SSH host: it is copied there when a terminal is opened, keeps the terminal there, and is
//! asked what it keeps. A host it cannot run on keeps its terminals with the connection, as before.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use orcxide_daemon::relay::{DIRECTORY, Left};
use sha2::{Digest as _, Sha256};

use crate::i18n::tr;
use crate::remotes::{Reach, quoted};

/// The relay of this machine, to be copied to hosts.
#[derive(Debug, Clone)]
pub struct Relay {
    program: PathBuf,
    /// The directory of the home of a host it is put in: another program has another one.
    directory: String,
}

impl Relay {
    /// `$ORCXIDE_RELAY`, else the program beside this one.
    pub fn of_this_program() -> Option<Self> {
        let chosen = std::env::var_os("ORCXIDE_RELAY").map(PathBuf::from);
        let beside = || {
            Some(
                std::env::current_exe()
                    .ok()?
                    .with_file_name("orcxide-relay"),
            )
        };
        Self::at(chosen.or_else(beside)?)
    }

    pub fn at(program: PathBuf) -> Option<Self> {
        let hash: String = Sha256::digest(std::fs::read(&program).ok()?)[..8]
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            });
        Some(Self {
            program,
            directory: format!("{DIRECTORY}/relay-{hash}"),
        })
    }

    /// The line of a shell of this machine that puts the relay on the host, when it can run there and is not there.
    pub fn deploy(&self, reach: &Reach, ssh: &Path) -> String {
        let mut to = vec![quoted(&ssh.to_string_lossy())];
        to.extend(reach.options.iter().map(|option| quoted(option)));
        to.extend(["--".to_owned(), quoted(&reach.destination)]);
        let to = to.join(" ");
        let directory = &self.directory;
        let system = format!("Linux {}", std::env::consts::ARCH);
        // 4: it is wanted and missing.
        let check = format!(
            "\"$HOME/{directory}/orcxide-relay\" --version >/dev/null 2>&1 && exit 0; \
             [ \"$(uname -sm)\" = {} ] && exit 4; exit 3",
            quoted(&system)
        );
        let copy = format!(
            "umask 077; d=\"$HOME/{directory}\"; mkdir -p \"$d\" && cat >\"$d/upload.$$\" && \
             chmod 700 \"$d/upload.$$\" && mv \"$d/upload.$$\" \"$d/orcxide-relay\""
        );
        format!(
            "{to} {}; [ $? -ne 4 ] || {{ printf '%s\\n' {}; {to} {} <{}; }}",
            quoted(&format!("sh -c {}", quoted(&check))),
            quoted(tr("Copying orcxide-relay to the host…")),
            quoted(&format!("sh -c {}", quoted(&copy))),
            quoted(&self.program.to_string_lossy()),
        )
    }

    /// `command`, a command for the shell of a host, run in the session `key` of the relay there; as it is where the
    /// relay does not run.
    pub fn keeping(&self, key: &str, label: &str, command: &str) -> String {
        let script = format!(
            "r=\"$HOME/{}/orcxide-relay\"; if \"$r\" --version >/dev/null 2>&1; then \
             exec \"$r\" attach --key {} --label {} -- sh -c {}; fi; {command}",
            self.directory,
            quoted(key),
            quoted(label),
            quoted(command),
        );
        format!("exec sh -c {}", quoted(&script))
    }
}

/// Run the relay of a host with `arguments`, whichever version is there.
fn ask_line(arguments: &str) -> String {
    let script = format!(
        "for r in \"$HOME/{DIRECTORY}\"/relay-*/orcxide-relay; do \
         \"$r\" --version >/dev/null 2>&1 && exec \"$r\" {arguments}; done; \
         [ {} = list ] && echo '[]'; exit 0",
        quoted(arguments.split(' ').next().unwrap_or_default()),
    );
    format!("sh -c {}", quoted(&script))
}

/// What the relay of a host keeps.
///
/// # Errors
///
/// When the host cannot be asked, or its answer not read.
pub fn list(reach: &Reach, ssh: &Path) -> Result<Vec<Left>, String> {
    let said = reach.run(ssh, &ask_line("list"))?;
    serde_json::from_slice(&said).map_err(|error| error.to_string())
}

/// The command of a host that ends the sessions of `keys`.
fn ending(keys: &[String]) -> String {
    let keys: Vec<String> = keys.iter().map(|key| quoted(key)).collect();
    ask_line(&format!("end {}", keys.join(" ")))
}

/// End the sessions of `keys` on a host.
///
/// # Errors
///
/// When the host cannot be asked.
pub fn end(reach: &Reach, ssh: &Path, keys: &[String]) -> Result<(), String> {
    reach.run(ssh, &ending(keys)).map(drop)
}

/// [`end`] without waiting: it goes on when the window has closed meanwhile.
pub fn end_aside(reach: &Reach, ssh: &Path, keys: &[String]) {
    let started = Command::new(ssh)
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
        .args(&reach.options)
        .args(["--", &reach.destination, &ending(keys)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = started {
        thread::spawn(move || child.wait());
    }
}
