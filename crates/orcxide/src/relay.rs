// Putting the relay on a host, keeping terminals in it and ending them follow Orca
// (https://github.com/stablyai/orca), commit 482c3f76: src/main/ssh.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide-relay` on an SSH host: it is copied there when a terminal is opened, keeps the terminal there, and is
//! asked what it keeps. A host it cannot run on keeps its terminals with the connection, as before.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use orcxide_daemon::relay::{DIRECTORY, Left, tunnel};
use sha2::{Digest as _, Sha256};

use crate::i18n::tr;
use crate::remotes::{Reach, quoted};

/// The relays that can be copied to hosts: the one of this machine, and those built for other systems.
#[derive(Debug, Clone)]
pub struct Relay {
    /// The system a program is for, as `uname -sm` of a host names it, and the program.
    programs: Vec<(String, PathBuf)>,
    /// The directory of the home of a host it is put in: other programs have another one.
    directory: String,
}

/// What a relay for another system is named like beside the program: `orcxide-relay-linux-aarch64`.
pub const PREFIX: &str = "orcxide-relay-";

/// The systems of hosts a relay is looked for, as `uname -sm` names them.
const SYSTEMS: [&str; 4] = [
    "Linux x86_64",
    "Linux aarch64",
    "Darwin arm64",
    "Darwin x86_64",
];

/// The name of the file of the relay for `system`.
fn name_of(system: &str) -> String {
    format!("{PREFIX}{}", system.to_lowercase().replace(' ', "-"))
}

/// The relays for named systems that lie beside `program`.
pub fn built_beside(program: &Path) -> Vec<PathBuf> {
    SYSTEMS
        .iter()
        .map(|system| program.with_file_name(name_of(system)))
        .filter(|file| file.is_file())
        .collect()
}

/// The relays that lie beside `program`, and what `$ORCXIDE_RELAY` names for hosts like this machine.
fn found(program: &Path, chosen: Option<PathBuf>) -> Vec<(String, PathBuf)> {
    let own = format!("Linux {}", std::env::consts::ARCH);
    let mut programs: Vec<(String, PathBuf)> = SYSTEMS
        .iter()
        .map(|system| (*system, program.with_file_name(name_of(system))))
        .filter(|(_, file)| file.is_file())
        .map(|(system, file)| (system.to_owned(), file))
        .collect();
    let listed = programs.iter().any(|(system, _)| *system == own);
    // The one built with this program, unless one was built for such hosts on purpose.
    let beside = || (!listed).then(|| program.with_file_name("orcxide-relay"));
    if let Some(program) = chosen.or_else(beside).filter(|file| file.is_file()) {
        programs.retain(|(system, _)| *system != own);
        programs.push((own, program));
    }
    programs
}

impl Relay {
    /// `$ORCXIDE_RELAY`, else the program beside this one; and the relays for other systems that are there.
    pub fn of_this_program() -> Option<Self> {
        let chosen = std::env::var_os("ORCXIDE_RELAY").map(PathBuf::from);
        Self::of(found(&std::env::current_exe().ok()?, chosen))
    }

    #[cfg(test)]
    pub fn at(program: PathBuf) -> Option<Self> {
        Self::of(vec![(format!("Linux {}", std::env::consts::ARCH), program)])
    }

    fn of(programs: Vec<(String, PathBuf)>) -> Option<Self> {
        let mut digest = Sha256::new();
        for (system, program) in &programs {
            let content = std::fs::read(program).ok()?;
            digest.update(system);
            digest.update(Sha256::digest(content));
        }
        let hash: String = digest.finalize()[..8]
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            });
        (!programs.is_empty()).then(|| Self {
            programs,
            directory: format!("{DIRECTORY}/relay-{hash}"),
        })
    }

    /// The line of a shell of this machine that puts the relay on the host, when one can run there and is not there.
    pub fn deploy(&self, reach: &Reach, ssh: &Path) -> String {
        let mut to = vec![quoted(&ssh.to_string_lossy())];
        to.extend(reach.options.iter().map(|option| quoted(option)));
        to.extend(["--".to_owned(), quoted(&reach.destination)]);
        let to = to.join(" ");
        let directory = &self.directory;
        // From 4 on: the relay of that number is wanted and missing.
        let mut wanted = String::new();
        for (number, (system, _)) in self.programs.iter().enumerate() {
            let _ = write!(wanted, "{}) exit {};; ", quoted(system), number + 4);
        }
        let check = format!(
            "\"$HOME/{directory}/orcxide-relay\" --version >/dev/null 2>&1 && exit 0; \
             case \"$(uname -sm)\" in {wanted}esac; exit 3"
        );
        let copy = format!(
            "umask 077; d=\"$HOME/{directory}\"; mkdir -p \"$d\" && cat >\"$d/upload.$$\" && \
             chmod 700 \"$d/upload.$$\" && mv \"$d/upload.$$\" \"$d/orcxide-relay\""
        );
        let copy = quoted(&format!("sh -c {}", quoted(&copy)));
        let said = quoted(tr("Copying orcxide-relay to the host…"));
        let mut copies = String::new();
        for (number, (_, program)) in self.programs.iter().enumerate() {
            let program = quoted(&program.to_string_lossy());
            let _ = write!(
                copies,
                "{}) printf '%s\\n' {said}; {to} {copy} <{program};; ",
                number + 4
            );
        }
        format!(
            "{to} {}; case $? in {copies}esac",
            quoted(&format!("sh -c {}", quoted(&check))),
        )
    }

    /// Put the relay on the host and give the command that carries connections from there (`orcxide-relay tunnel`);
    /// nothing when it cannot run there, as on a host of a system it was not built for.
    pub fn tunnel(&self, reach: &Reach, ssh: &Path) -> Option<String> {
        let deployed = Command::new("sh")
            .args(["-c", &self.deploy(reach, ssh)])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        deployed.ok()?;
        let script = format!("exec \"$HOME/{}/orcxide-relay\" tunnel", self.directory);
        let command = format!("sh -c {}", quoted(&script));
        // With no input it says what it is and ends.
        let said = reach.run(ssh, &command).ok()?;
        let said = String::from_utf8_lossy(&said);
        said.lines()
            .any(|line| line == tunnel::HELLO)
            .then_some(command)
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

/// The arguments of each program in front on the terminal of the session `key` of a host.
///
/// # Errors
///
/// When the host cannot be asked, or its relay does not tell.
pub fn front(reach: &Reach, ssh: &Path, key: &str) -> Result<Vec<Vec<String>>, String> {
    let said = reach.run(ssh, &ask_line(&format!("front {}", quoted(key))))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_host_is_given_the_relay_of_its_system() {
        let root = std::env::temp_dir().join(format!("orcxide-relays-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(&home).expect("directories");
        let program = root.join("orcxide");
        let relay = |name: &str| {
            std::fs::write(root.join(name), format!("#!/bin/sh\necho {name}\n")).expect("write");
        };
        assert!(Relay::of(found(&program, None)).is_none());
        for name in [
            "orcxide-relay",
            "orcxide-relay-linux-aarch64",
            "orcxide-relay-darwin-arm64",
        ] {
            relay(name);
        }
        let relays = Relay::of(found(&program, None)).expect("relays");
        // A host that says what `uname` is to say, with a home of its own.
        let ssh = root.join("ssh");
        let host = format!(
            "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift 2\nexport HOME={} PATH={}:$PATH\nexec sh -c \"$1\"\n",
            quoted(&home.to_string_lossy()),
            quoted(&root.join("bin").to_string_lossy()),
        );
        crate::stand_in::write(&ssh, &host);
        std::fs::create_dir_all(root.join("bin")).expect("directories");
        let given = |system: &str| {
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(&home).expect("a home");
            crate::stand_in::write(
                root.join("bin/uname"),
                &format!("#!/bin/sh\necho {system}\n"),
            );
            let reach = Reach {
                destination: "box".to_owned(),
                ..Reach::default()
            };
            let ran = Command::new("sh")
                .args(["-c", &relays.deploy(&reach, &ssh)])
                .stdout(Stdio::null())
                .status()
                .expect("sh");
            assert!(ran.success(), "{system}");
            std::fs::read_to_string(home.join(&relays.directory).join("orcxide-relay")).ok()
        };
        let own = format!("Linux {}", std::env::consts::ARCH);
        let other = if std::env::consts::ARCH == "aarch64" {
            "Linux x86_64"
        } else {
            "Linux aarch64"
        };
        if std::env::consts::ARCH == "x86_64" {
            assert_eq!(
                given(other),
                Some("#!/bin/sh\necho orcxide-relay-linux-aarch64\n".to_owned())
            );
        }
        assert_eq!(
            given(&own),
            Some("#!/bin/sh\necho orcxide-relay\n".to_owned())
        );
        assert_eq!(
            given("Darwin arm64"),
            Some("#!/bin/sh\necho orcxide-relay-darwin-arm64\n".to_owned())
        );
        assert_eq!(given("SunOS sun4u"), None);
        // One built for hosts like this machine is preferred to the one built with the program.
        let named = name_of(&own);
        relay(&named);
        let preferred = found(&program, None);
        assert!(
            preferred.contains(&(own, root.join(named))),
            "{preferred:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
