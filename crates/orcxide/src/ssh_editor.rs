// Ported from Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/editor/launch/remote-ssh-editor-launcher.ts
//   src/main/external-editors/remote-ssh-editor-launch.ts
//   src/main/ssh/external-editors/vscode-ssh-authority.ts
//   src/main/ssh/external-editors/zed-ssh-url.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Opening a directory of an SSH host in an editor of this machine that connects to it by itself.

use std::path::Path;

use crate::ssh_target::SshTarget;

/// How an editor is told of a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `--remote ssh-remote+<authority>`, of VS Code and Cursor.
    VsCode { cursor: bool },
    /// An `ssh://` address.
    Zed,
}

/// Why an editor cannot be given the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// What the address of the editor cannot carry needs a name in `~/.ssh/config`.
    AliasRequired,
    Invalid,
}

/// Which of these the command `command` is, by the name of its program.
pub fn kind(command: &str) -> Option<Kind> {
    let program = command.split_whitespace().next()?;
    let name = Path::new(program).file_name()?.to_str()?.to_lowercase();
    match name.as_str() {
        "code" | "code-insiders" => Some(Kind::VsCode { cursor: false }),
        "cursor" | "grok-build" => Some(Kind::VsCode { cursor: true }),
        "zed" | "zeditor" => Some(Kind::Zed),
        _ => None,
    }
}

fn plain(part: &str) -> bool {
    !part.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}')
}

fn checked(target: &SshTarget) -> Result<(&str, &str), Refused> {
    let (host, user) = (target.host.trim(), target.username.trim());
    let good = !host.is_empty()
        && !host.starts_with('-')
        && plain(&target.host)
        && plain(&target.username)
        && target.port != 0;
    good.then_some((host, user)).ok_or(Refused::Invalid)
}

/// What VS Code is given after `ssh-remote+`. It carries no port, so another than 22 needs a name of
/// `~/.ssh/config`.
fn authority(target: &SshTarget) -> Result<String, Refused> {
    let (host, user) = checked(target)?;
    if target.port != 22 {
        return Err(Refused::AliasRequired);
    }
    Ok(if user.is_empty() {
        host.to_owned()
    } else {
        format!("{user}@{host}")
    })
}

/// Everything but what a path or a user of an address may hold.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// `ssh://[user@]host[:port]/path`; Zed connects through the local `ssh` and its configuration.
fn zed_url(target: &SshTarget, path: &str) -> Result<String, Refused> {
    let (host, user) = checked(target)?;
    let literal = |c: char| c.is_ascii_alphanumeric() || "._~-".contains(c);
    let ipv6 = host.contains(':')
        && host
            .chars()
            .all(|c| c.is_ascii_hexdigit() || ":.".contains(c));
    let host = if host.chars().all(literal) {
        host.to_owned()
    } else if ipv6 {
        format!("[{host}]")
    } else {
        return Err(Refused::AliasRequired);
    };
    // The address carries only user, host and port.
    if target.identity_file.is_some()
        || target.jump_host.is_some()
        || target.proxy_command.is_some()
    {
        return Err(Refused::AliasRequired);
    }
    let user = if user.is_empty() {
        String::new()
    } else {
        format!("{}@", encoded(user))
    };
    let port = if target.port == 22 {
        String::new()
    } else {
        format!(":{}", target.port)
    };
    let path: Vec<String> = path.split('/').map(encoded).collect();
    Ok(format!("ssh://{user}{host}{port}{}", path.join("/")))
}

/// The arguments that open the directory `path` of the host `target`, after those of the command itself.
pub fn arguments(kind: Kind, target: &SshTarget, path: &str) -> Result<Vec<String>, Refused> {
    if !path.starts_with('/') {
        return Err(Refused::Invalid);
    }
    match kind {
        Kind::Zed => Ok(vec![zed_url(target, path)?]),
        Kind::VsCode { cursor } => {
            let authority = format!("ssh-remote+{}", authority(target)?);
            // Editors never stat a remote path: a dot in its name means a file, unless a slash follows it.
            let name = path.rsplit('/').next().unwrap_or_default();
            let path = if name.contains('.') {
                format!("{path}/")
            } else {
                path.to_owned()
            };
            let mut arguments = vec!["--remote".to_owned(), authority, path];
            // Cursor may reuse the last window.
            if cursor {
                arguments.insert(0, "--new-window".to_owned());
            }
            Ok(arguments)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(host: &str, username: &str, port: u16) -> SshTarget {
        SshTarget {
            label: "box".to_owned(),
            host: host.to_owned(),
            username: username.to_owned(),
            port,
            ..SshTarget::default()
        }
    }

    #[test]
    fn each_editor_is_told_of_the_host_its_way() {
        assert_eq!(
            kind("code --reuse-window"),
            Some(Kind::VsCode { cursor: false })
        );
        assert_eq!(kind("/usr/bin/zeditor"), Some(Kind::Zed));
        assert_eq!(kind("idea"), None);
        let code = Kind::VsCode { cursor: false };
        assert_eq!(
            arguments(code, &target("box", "me", 22), "/srv/app.v2").expect("told"),
            ["--remote", "ssh-remote+me@box", "/srv/app.v2/"]
        );
        let cursor = Kind::VsCode { cursor: true };
        assert_eq!(
            arguments(cursor, &target("box", "", 22), "/srv/app").expect("told"),
            ["--new-window", "--remote", "ssh-remote+box", "/srv/app"]
        );
        assert_eq!(
            arguments(code, &target("box", "", 2222), "/srv"),
            Err(Refused::AliasRequired)
        );
        assert_eq!(
            arguments(Kind::Zed, &target("::1", "a b", 2222), "/srv/a b").expect("told"),
            ["ssh://a%20b@[::1]:2222/srv/a%20b"]
        );
        let jumped = SshTarget {
            jump_host: Some("bastion".to_owned()),
            ..target("box", "", 22)
        };
        assert_eq!(
            arguments(Kind::Zed, &jumped, "/srv"),
            Err(Refused::AliasRequired)
        );
        assert_eq!(
            arguments(Kind::Zed, &target("-oProxyCommand=x", "", 22), "/srv"),
            Err(Refused::Invalid)
        );
    }
}
