//! Repositories on hosts that are reached with `ssh`: their worktrees, shells in them, and forwarded ports.

use crate::i18n::{tr, trf};
use crate::ssh_target::SshTarget;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use orcxide_core::{Error, Git, LARGEST_SHOWN};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    /// As `ssh` takes it: a name of the SSH configuration, or `user@host`.
    pub host: String,
    /// The repository on that host.
    pub repository: PathBuf,
    /// Ports of the host that are reached on this machine while a shell is open.
    #[serde(default)]
    pub forward: Vec<u16>,
}

/// How `ssh` is told to reach the host of a remote repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    pub options: Vec<String>,
    pub sshfs_options: Vec<String>,
    /// What comes after the `--`.
    pub destination: String,
}

impl Reach {
    /// The host that was added under the name `name`, or else `name` as `ssh` takes it.
    #[must_use]
    pub fn of(name: &str, targets: &[SshTarget]) -> Self {
        targets.iter().find(|t| t.label == name).map_or_else(
            || Self {
                destination: name.to_owned(),
                ..Self::default()
            },
            |target| Self {
                options: target.ssh_options(),
                sshfs_options: target.sshfs_options(),
                destination: target.host.clone(),
            },
        )
    }

    /// The arguments of `ssh` that end in the command `command` of the host.
    fn arguments(&self, mut before: Vec<String>, command: String) -> Vec<String> {
        before.extend(self.options.iter().cloned());
        before.extend(["--".to_owned(), self.destination.clone(), command]);
        before
    }

    /// Run `command` on the host without asking the user anything, and give what it printed.
    ///
    /// # Errors
    ///
    /// When `ssh` or the command fails, with what was said on standard error.
    pub fn run(&self, ssh: &Path, command: &str) -> Result<Vec<u8>, String> {
        let asked = self.arguments(
            ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]
                .map(str::to_owned)
                .into(),
            command.to_owned(),
        );
        let done = Command::new(ssh)
            .args(asked)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("ssh: {error}"))?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("{}: {}", self.destination, clean(said.trim())));
        }
        Ok(done.stdout)
    }
}

impl Reach {
    /// [`Self::run`], with what is printed written to `to` as it arrives.
    ///
    /// # Errors
    ///
    /// As [`Self::run`].
    pub fn save(&self, ssh: &Path, command: &str, to: std::fs::File) -> Result<(), String> {
        let asked = self.arguments(
            ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]
                .map(str::to_owned)
                .into(),
            command.to_owned(),
        );
        let done = Command::new(ssh)
            .args(asked)
            .stdin(Stdio::null())
            .stdout(to)
            .output()
            .map_err(|error| format!("ssh: {error}"))?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("{}: {}", self.destination, clean(said.trim())));
        }
        Ok(())
    }

    /// Run `command` there with `input` on its standard input, without asking anything, and give what it printed.
    ///
    /// # Errors
    ///
    /// As [`Self::run`].
    pub fn send(&self, ssh: &Path, command: &str, input: Vec<u8>) -> Result<Vec<u8>, String> {
        let asked = self.arguments(
            ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]
                .map(str::to_owned)
                .into(),
            command.to_owned(),
        );
        let failed = |error: io::Error| format!("ssh: {error}");
        let mut child = Command::new(ssh)
            .args(asked)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        // Aside, so that what is said meanwhile is read.
        let writing =
            (child.stdin.take()).map(|mut stdin| thread::spawn(move || stdin.write_all(&input)));
        let done = child.wait_with_output().map_err(failed)?;
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("{}: {}", self.destination, clean(said.trim())));
        }
        match writing.map(thread::JoinHandle::join) {
            Some(Ok(written)) => written.map(|()| done.stdout).map_err(failed),
            _ => Err(tr("ssh: the text was not sent").to_owned()),
        }
    }
}

/// The `git` of a host, asked over `ssh`.
pub struct Over {
    pub reach: Reach,
    pub ssh: PathBuf,
}

impl Git for Over {
    fn output(&self, directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error> {
        let Some(directory) = directory.to_str() else {
            return Err(Error::Invalid(tr("The path is not UTF-8").to_owned()));
        };
        // Every word is quoted: the shell of the host reads the line.
        let command = arguments.iter().fold(
            format!("env GIT_TERMINAL_PROMPT=0 git -C {}", quoted(directory)),
            |line, argument| format!("{line} {}", quoted(argument)),
        );
        self.reach.run(&self.ssh, &command).map_err(|said| {
            // A command that only failed says nothing, as here.
            let silent = said == format!("{}: ", self.reach.destination);
            Error::Git(if silent { String::new() } else { said })
        })
    }

    fn content(&self, file: &Path) -> Result<Option<Vec<u8>>, Error> {
        let Some(file) = file.to_str() else {
            return Ok(None);
        };
        // The mark tells an empty file from one that is not to be read.
        let script = format!(
            "if [ -f \"$1\" ] && [ ! -L \"$1\" ] && [ \"$(wc -c < \"$1\")\" -le {LARGEST_SHOWN} ]; \
             then printf x && cat -- \"$1\"; fi"
        );
        let command = format!("sh -c {} sh {}", quoted(&script), quoted(file));
        let said = self.reach.run(&self.ssh, &command).map_err(Error::Git)?;
        Ok(said.strip_prefix(b"x").map(<[u8]>::to_vec))
    }

    fn counts_new_files(&self) -> bool {
        false
    }
}

/// What a host says is shown as text, without what would steer the terminal.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

impl Remote {
    /// # Errors
    ///
    /// When the host would be read as an option, or the repository is not an absolute path.
    pub fn check(&self) -> Result<(), String> {
        let plain = |text: &str| !text.is_empty() && !text.chars().any(char::is_control);
        if !plain(&self.host) || self.host.starts_with('-') {
            return Err(trf(
                "remotes: {} is not a host",
                &[&format!("{:?}", self.host)],
            ));
        }
        let repository = self.repository.to_str().filter(|path| plain(path));
        if repository.is_none() || !self.repository.is_absolute() {
            return Err(trf(
                "remotes {}: the repository is an absolute path on that host",
                &[&self.host],
            ));
        }
        if self.forward.contains(&0) {
            return Err(trf("remotes {}: there is no port 0", &[&self.host]));
        }
        Ok(())
    }

    /// The arguments of `ssh` for a shell in the repository, with its ports forwarded.
    #[must_use]
    pub fn shell(&self, reach: &Reach) -> Vec<String> {
        let mut arguments = vec!["-t".to_owned()];
        for port in &self.forward {
            arguments.extend(["-L".to_owned(), format!("{port}:localhost:{port}")]);
        }
        let command = format!(
            "cd {} && exec \"${{SHELL:-/bin/sh}}\" -l",
            quoted(&self.repository.to_string_lossy())
        );
        reach.arguments(arguments, command)
    }

    /// The arguments of `ssh` to run the agent `program` of the host in the repository, with the flags of what it may
    /// do without asking. As in Orca, Claude Code is not given its bypass where the sign-in is root: it refuses it.
    #[must_use]
    pub fn agent(
        &self,
        reach: &Reach,
        program: &str,
        permission: &[String],
        arguments: &[String],
    ) -> Vec<String> {
        let started = |permission: &[String]| {
            permission
                .iter()
                .chain(arguments)
                .fold(format!("exec {program}"), |line, argument| {
                    format!("{line} {}", quoted(argument))
                })
        };
        let bypass = program == "claude"
            && permission
                .iter()
                .any(|flag| flag == "--dangerously-skip-permissions");
        let line = if bypass {
            // The login shell may be one that does not read this.
            let script = format!(
                "if [ \"$(id -u)\" = 0 ] && [ -z \"$IS_SANDBOX$CLAUDE_CODE_BUBBLEWRAP\" ]; then echo {}; {}; fi; {}",
                quoted(
                    "[orcxide] Claude won't use Full access while it runs as root, so it was started without \
                     --dangerously-skip-permissions, under Claude's own permission default."
                ),
                started(&[]),
                started(permission)
            );
            format!("exec sh -c {}", quoted(&script))
        } else {
            started(permission)
        };
        let command = format!(
            "cd {} && exec \"${{SHELL:-/bin/sh}}\" -lc {}",
            quoted(&self.repository.to_string_lossy()),
            // Through a login shell, which knows where the user installed it.
            quoted(&line)
        );
        reach.arguments(vec!["-t".to_owned()], command)
    }

    /// Where the repository is put on this machine, under `root`.
    #[must_use]
    pub fn mount_point(&self, root: &Path) -> PathBuf {
        let name = self.repository.file_name().unwrap_or_default();
        root.join(self.host.replace('/', "_")).join(name)
    }

    /// Put the repository under `root` with `sshfs`, so that its files are read and changed as local ones.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, is not empty, or `sshfs` fails.
    pub fn mount(&self, reach: &Reach, sshfs: &Path, root: &Path) -> Result<PathBuf, String> {
        let point = self.mount_point(root);
        let failed = |error: std::io::Error| format!("{}: {error}", point.display());
        std::fs::create_dir_all(&point).map_err(failed)?;
        // Something there would be hidden by the mount.
        if std::fs::read_dir(&point).map_err(failed)?.next().is_some() {
            return Err(trf(
                "{} is not empty: is it mounted already?",
                &[&point.display().to_string()],
            ));
        }
        let status = Command::new(sshfs)
            .args([
                "-o",
                "reconnect,ServerAliveInterval=15,ServerAliveCountMax=3,idmap=user",
            ])
            .args(&reach.sshfs_options)
            .arg(format!(
                "{}:{}",
                reach.destination,
                self.repository.display()
            ))
            .arg(&point)
            .status()
            .map_err(|error| format!("sshfs: {error}"))?;
        if !status.success() {
            return Err(trf("sshfs failed for {}", &[&self.host]));
        }
        Ok(point)
    }

    /// The worktrees of the repository, each with its branch, asked of the host without asking the user anything.
    ///
    /// # Errors
    ///
    /// When `ssh` or `git` there fails.
    pub fn worktrees(
        &self,
        reach: &Reach,
        ssh: &Path,
    ) -> Result<Vec<(String, Option<String>)>, String> {
        let command = format!(
            "git -C {} worktree list --porcelain",
            quoted(&self.repository.to_string_lossy())
        );
        let said = reach.run(ssh, &command)?;
        let mut found: Vec<(String, Option<String>)> = Vec::new();
        for line in String::from_utf8_lossy(&said).lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                found.push((clean(path), None));
            } else if let (Some(branch), Some(last)) =
                (line.strip_prefix("branch refs/heads/"), found.last_mut())
            {
                last.1 = Some(clean(branch));
            }
        }
        Ok(found)
    }
}

/// `text` as one word of a POSIX shell.
pub fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    #[test]
    fn a_host_is_asked_and_gets_the_path_as_one_word() {
        let root = std::env::temp_dir().join(format!("orcxide-remote-{}", std::process::id()));
        let repository = root.join("a 'quoted' $(repo)");
        fs::create_dir_all(&repository).expect("directory");
        let git = |arguments: &[&str]| {
            let done = Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(arguments)
                .output()
                .expect("git");
            assert!(done.status.success(), "{arguments:?}");
        };
        git(&["init", "-q", "-b", "trunk"]);
        // A host that runs what it is sent with its shell, as sshd does.
        let ssh = root.join("ssh");
        crate::stand_in::write(
            &ssh,
            "#!/bin/sh\nfor last; do :; done\nexec sh -c \"$last\"\n",
        );
        let remote = Remote {
            host: "box".to_owned(),
            repository: repository.clone(),
            forward: vec![3000],
        };
        assert_eq!(remote.check(), Ok(()));
        let reach = Reach::of("box", &[]);
        let found = remote.worktrees(&reach, &ssh).expect("worktrees");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.as_deref(), Some("trunk"));
        let shell = remote.shell(&reach);
        assert_eq!(shell[..5], ["-t", "-L", "3000:localhost:3000", "--", "box"]);
        assert!(shell[5].starts_with("cd '"), "{}", shell[5]);
        let agent = remote.agent(&reach, "claude", &[], &[]);
        assert_eq!(agent[..3], ["-t", "--", "box"]);
        assert!(agent[3].ends_with("-lc 'exec claude'"), "{}", agent[3]);
        let bypass = ["--dangerously-skip-permissions".to_owned()];
        let agent = remote.agent(&reach, "claude", &bypass, &[]);
        for part in [
            "\"$(id -u)\" = 0",
            "then echo",
            "exec claude; fi; exec claude",
        ] {
            assert!(agent[3].contains(part), "{part}: {}", agent[3]);
        }
        // A mount that leaves what was asked of it where the files would be.
        let sshfs = root.join("sshfs");
        crate::stand_in::write(
            &sshfs,
            "#!/bin/sh\nfor last; do :; done\necho \"$3\" > \"$last/asked\"\n",
        );
        let point = remote
            .mount(&reach, &sshfs, &root.join("mounts"))
            .expect("mounted");
        assert!(point.ends_with("box/a 'quoted' $(repo)"), "{point:?}");
        let asked = fs::read_to_string(point.join("asked")).expect("asked");
        assert_eq!(asked.trim(), format!("box:{}", repository.display()));
        assert!(remote.mount(&reach, &sshfs, &root.join("mounts")).is_err());
        let added = SshTarget {
            label: "box".to_owned(),
            host: "10.0.0.1".to_owned(),
            port: 2222,
            ..SshTarget::default()
        };
        let shell = remote.shell(&Reach::of("box", &[added]));
        assert_eq!(
            shell[..7],
            [
                "-t",
                "-L",
                "3000:localhost:3000",
                "-p",
                "2222",
                "--",
                "10.0.0.1"
            ]
        );
        for host in ["", "-oProxyCommand=x", "a\nb"] {
            let bad = Remote {
                host: host.to_owned(),
                ..remote.clone()
            };
            assert!(bad.check().is_err(), "{host:?}");
        }
        let _ = fs::remove_dir_all(&root);
    }
}
