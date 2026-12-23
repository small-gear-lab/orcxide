//! Repositories on hosts that are reached with `ssh`: their worktrees, shells in them, and forwarded ports.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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

impl Remote {
    /// # Errors
    ///
    /// When the host would be read as an option, or the repository is not an absolute path.
    pub fn check(&self) -> Result<(), String> {
        let plain = |text: &str| !text.is_empty() && !text.chars().any(char::is_control);
        if !plain(&self.host) || self.host.starts_with('-') {
            return Err(format!("remotes: {:?} is not a host", self.host));
        }
        let repository = self.repository.to_str().filter(|path| plain(path));
        if repository.is_none() || !self.repository.is_absolute() {
            return Err(format!(
                "remotes {}: the repository is an absolute path on that host",
                self.host
            ));
        }
        if self.forward.contains(&0) {
            return Err(format!("remotes {}: there is no port 0", self.host));
        }
        Ok(())
    }

    /// The arguments of `ssh` for a shell in the repository, with its ports forwarded.
    #[must_use]
    pub fn shell(&self) -> Vec<String> {
        let mut arguments = vec!["-t".to_owned()];
        for port in &self.forward {
            arguments.extend(["-L".to_owned(), format!("{port}:localhost:{port}")]);
        }
        let command = format!(
            "cd {} && exec \"${{SHELL:-/bin/sh}}\" -l",
            quoted(&self.repository.to_string_lossy())
        );
        arguments.extend(["--".to_owned(), self.host.clone(), command]);
        arguments
    }

    /// The worktrees of the repository, each with its branch, asked of the host without asking the user anything.
    ///
    /// # Errors
    ///
    /// When `ssh` or `git` there fails.
    pub fn worktrees(&self, ssh: &Path) -> Result<Vec<(String, Option<String>)>, String> {
        let command = format!(
            "git -C {} worktree list --porcelain",
            quoted(&self.repository.to_string_lossy())
        );
        let done = Command::new(ssh)
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "--"])
            .args([&self.host, &command])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("ssh: {error}"))?;
        // What a host says is shown as text, without what would steer the terminal.
        let clean = |text: &str| text.chars().filter(|c| !c.is_control()).collect::<String>();
        if !done.status.success() {
            let said = String::from_utf8_lossy(&done.stderr);
            return Err(format!("{}: {}", self.host, clean(said.trim())));
        }
        let mut found: Vec<(String, Option<String>)> = Vec::new();
        for line in String::from_utf8_lossy(&done.stdout).lines() {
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
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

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
        fs::write(
            &ssh,
            "#!/bin/sh\nfor last; do :; done\nexec sh -c \"$last\"\n",
        )
        .expect("write");
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).expect("mode");
        let remote = Remote {
            host: "box".to_owned(),
            repository: repository.clone(),
            forward: vec![3000],
        };
        assert_eq!(remote.check(), Ok(()));
        let found = remote.worktrees(&ssh).expect("worktrees");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.as_deref(), Some("trunk"));
        let shell = remote.shell();
        assert_eq!(shell[..5], ["-t", "-L", "3000:localhost:3000", "--", "box"]);
        assert!(shell[5].starts_with("cd '"), "{}", shell[5]);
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
