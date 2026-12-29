// The fields of a host, how what is typed for one is read, what is refused and the wording follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/ssh-host-form/ssh-target-draft.ts
//   src/renderer/src/components/settings/ssh/targets/ssh-target-save-payload.ts
//   src/renderer/src/components/ssh-host-form/SshHostAdvancedFields.tsx (commit ff0a65441)
//   src/renderer/src/components/sidebar/host-admission/ssh/ssh-target-duplicate.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The SSH hosts that were added in the window, and how `ssh` is told to reach one.
//!
//! The settings of a host end up on the command line of `ssh`, which hands some of them to a shell (`%h` in a
//! `ProxyCommand`), so a host, a user and a jump host take only the characters that such names have.

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

const fn usual_port() -> u16 {
    22
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_usual_port(port: &u16) -> bool {
    *port == 22
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshTarget {
    /// What it is called, and what `host` of a remote repository names.
    pub label: String,
    /// A host name, an address, or a name of `~/.ssh/config`.
    pub host: String,
    #[serde(default = "usual_port", skip_serializing_if = "is_usual_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_host: Option<String>,
    /// Run by `ssh` with a shell of this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_command: Option<String>,
    /// `false` keeps every `ssh` to a login of its own. On without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_reuse: Option<bool>,
    /// `false` leaves the host disconnected when orcxide starts. On without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnect_on_launch: Option<bool>,
}

/// A field of the form of a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Label,
    Host,
    Port,
    Username,
    IdentityFile,
    JumpHost,
    ProxyCommand,
}

impl Part {
    pub const ALL: [Self; 7] = [
        Self::Label,
        Self::Host,
        Self::Username,
        Self::Port,
        Self::IdentityFile,
        Self::JumpHost,
        Self::ProxyCommand,
    ];
}

/// The form of a host, as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub label: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub identity_file: String,
    pub jump_host: String,
    pub proxy_command: String,
    /// The two switches, which are on in an empty form.
    pub no_connection_reuse: bool,
    pub no_reconnect_on_launch: bool,
}

/// What `host`, `user@host:port` or `ssh://user@host:port` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHost {
    pub host: String,
    pub username: Option<String>,
    pub port: Port,
}

/// The port written with a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    Unsaid,
    /// Something is written that is no port.
    Bad,
    At(u16),
}

fn port_of(text: &str) -> Option<u16> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits
        .then(|| text.parse().ok())?
        .filter(|&port: &u16| port != 0)
}

fn written(text: &str) -> Port {
    port_of(text).map_or(Port::Bad, Port::At)
}

/// `host`, `host:port` or `[address]:port`; an address with several colons has no port.
fn host_and_port(text: &str) -> (String, Port) {
    if let Some((host, rest)) = text.strip_prefix('[').and_then(|t| t.split_once(']'))
        && !host.is_empty()
    {
        let port = rest.strip_prefix(':').map_or(Port::Unsaid, written);
        return (host.to_owned(), port);
    }
    match text.split_once(':') {
        Some((host, port)) if !host.is_empty() && !port.contains(':') => {
            (host.to_owned(), written(port))
        }
        _ => (text.to_owned(), Port::Unsaid),
    }
}

/// The parts of what was typed into the field of the host.
#[must_use]
pub fn parse_host_input(input: &str) -> Option<ParsedHost> {
    let input = input.trim();
    let url = input
        .get(..6)
        .filter(|start| start.eq_ignore_ascii_case("ssh://"));
    let input = if url.is_some() {
        input[6..].split(['/', '?', '#']).next().unwrap_or_default()
    } else {
        input
    };
    let (username, rest) = match input.rsplit_once('@') {
        Some((user, rest)) if !user.is_empty() => (Some(user.trim().to_owned()), rest.trim()),
        _ => (None, input),
    };
    let (host, port) = host_and_port(rest);
    (!host.is_empty()).then_some(ParsedHost {
        host,
        username,
        port,
    })
}

/// Without a label, a port other than the usual one is the only thing telling hosts behind one gateway apart.
#[must_use]
pub fn default_label(host: &str, username: &str, port: u16) -> String {
    let endpoint = match port {
        22 => host.to_owned(),
        _ if host.contains(':') => format!("[{host}]:{port}"),
        _ => format!("{host}:{port}"),
    };
    if username.is_empty() {
        endpoint
    } else {
        format!("{username}@{endpoint}")
    }
}

/// A name that is safe as a word of `ssh`, also where `ssh` hands it to a shell.
fn is_name(text: &str, also: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "._-".contains(c) || also.contains(c))
}

/// Text that is shown, and written into a file: one line of it.
fn is_line(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// Whether `label` can name a host: it is also a directory of a mount.
#[must_use]
pub fn is_label(label: &str) -> bool {
    !label.is_empty()
        && is_line(label)
        && !label.starts_with('-')
        && label.trim() == label
        && label != "."
        && label != ".."
}

impl SshTarget {
    /// # Errors
    ///
    /// The field that cannot be used, and why.
    pub fn check(&self) -> Result<(), (Part, String)> {
        let refused = |part, why: &'static str| Err((part, tr(why).to_owned()));
        // `:` and `%` for an IPv6 address with its zone.
        if !is_name(&self.host, ":%") {
            return refused(Part::Host, "Host or SSH config alias is required");
        }
        if !self.username.is_empty() && !is_name(&self.username, "@\\$+") {
            return refused(
                Part::Username,
                "The username holds characters that ssh cannot take",
            );
        }
        if self.port == 0 {
            return refused(Part::Port, "Port must be between 1 and 65535");
        }
        let file = self.identity_file.as_deref();
        if file.is_some_and(|file| file.is_empty() || !is_line(file)) {
            return refused(Part::IdentityFile, "The identity file is one path");
        }
        let jump = self.jump_host.as_deref();
        if jump.is_some_and(|jump| !is_name(jump, "@:,[]%")) {
            return refused(
                Part::JumpHost,
                "The jump host holds characters that ssh cannot take",
            );
        }
        let proxy = self.proxy_command.as_deref();
        if proxy.is_some_and(|proxy| proxy.is_empty() || !is_line(proxy)) {
            return refused(Part::ProxyCommand, "The proxy command is one line");
        }
        // Last: a label that was not typed is made from the fields above.
        if !is_label(&self.label) {
            return refused(
                Part::Label,
                "The label cannot start with - or hold line breaks",
            );
        }
        Ok(())
    }

    /// Whether the two reach the same account on the same machine.
    #[must_use]
    pub fn same_endpoint(&self, other: &Self) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
            && (self.username.is_empty()
                || other.username.is_empty()
                || self.username == other.username)
    }

    #[must_use]
    pub fn reuses_connection(&self) -> bool {
        self.connection_reuse != Some(false)
    }

    #[must_use]
    pub fn reconnects_on_launch(&self) -> bool {
        self.reconnect_on_launch != Some(false)
    }

    /// The options of `ssh` for this host.
    #[must_use]
    pub fn ssh_options(&self) -> Vec<String> {
        let mut options = Vec::new();
        let mut add = |flag: &str, value: String| options.extend([flag.to_owned(), value]);
        if self.port != 22 {
            add("-p", self.port.to_string());
        }
        if !self.username.is_empty() {
            add("-l", self.username.clone());
        }
        if let Some(file) = &self.identity_file {
            add("-i", file.clone());
        }
        if let Some(jump) = &self.jump_host {
            add("-J", jump.clone());
        }
        if let Some(proxy) = &self.proxy_command {
            add("-o", format!("ProxyCommand={proxy}"));
        }
        // The first value given of an option counts, so this stands before the path of a shared connection.
        if !self.reuses_connection() {
            add("-o", "ControlPath=none".to_owned());
        }
        options
    }

    /// The same as options of `sshfs`, which takes them as `-o Name=value` and splits at commas.
    #[must_use]
    pub fn sshfs_options(&self) -> Vec<String> {
        let port = (self.port != 22).then(|| self.port.to_string());
        let username = (!self.username.is_empty()).then(|| self.username.clone());
        [
            ("Port", port),
            ("User", username),
            ("IdentityFile", self.identity_file.clone()),
            ("ProxyJump", self.jump_host.clone()),
            ("ProxyCommand", self.proxy_command.clone()),
        ]
        .into_iter()
        .filter_map(|(name, value)| {
            let value = value?.replace('\\', "\\\\").replace(',', "\\,");
            Some(["-o".to_owned(), format!("{name}={value}")])
        })
        .flatten()
        .collect()
    }
}

impl Draft {
    /// The empty form of a new host.
    #[must_use]
    pub fn new() -> Self {
        Self {
            port: "22".to_owned(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn of(target: &SshTarget) -> Self {
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        Self {
            label: target.label.clone(),
            host: target.host.clone(),
            port: target.port.to_string(),
            username: target.username.clone(),
            identity_file: text(&target.identity_file),
            jump_host: text(&target.jump_host),
            proxy_command: text(&target.proxy_command),
            no_connection_reuse: !target.reuses_connection(),
            no_reconnect_on_launch: !target.reconnects_on_launch(),
        }
    }

    /// The host that the form describes.
    ///
    /// # Errors
    ///
    /// The field that cannot be used, and why.
    pub fn target(&self) -> Result<SshTarget, (Part, String)> {
        let parsed = parse_host_input(&self.host);
        let host = parsed
            .as_ref()
            .map_or_else(|| self.host.trim().to_owned(), |p| p.host.clone());
        let username = match self.username.trim() {
            "" => parsed
                .as_ref()
                .and_then(|p| p.username.clone())
                .unwrap_or_default(),
            typed => typed.to_owned(),
        };
        if host.is_empty() {
            return Err((
                Part::Host,
                tr("Host or SSH config alias is required").to_owned(),
            ));
        }
        let typed = self.port.trim();
        let (port, at) = match parsed.map_or(Port::Unsaid, |p| p.port) {
            // A port written with the host counts while the field of the port was left alone.
            Port::At(port) if typed.is_empty() || typed == "22" => (Some(port), Part::Port),
            Port::Bad => (None, Part::Host),
            _ => (port_of(typed), Part::Port),
        };
        let Some(port) = port else {
            return Err((at, tr("Port must be between 1 and 65535").to_owned()));
        };
        let optional = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        let label = optional(&self.label).unwrap_or_else(|| default_label(&host, &username, port));
        let target = SshTarget {
            label,
            host,
            port,
            username,
            identity_file: optional(&self.identity_file),
            jump_host: optional(&self.jump_host),
            proxy_command: optional(&self.proxy_command),
            connection_reuse: self.no_connection_reuse.then_some(false),
            reconnect_on_launch: self.no_reconnect_on_launch.then_some(false),
        };
        target.check()?;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(host: &str) -> Draft {
        Draft {
            host: host.to_owned(),
            ..Draft::new()
        }
    }

    #[test]
    fn what_is_typed_as_a_host_is_taken_apart() {
        let target = draft("deploy@server:2222").target().expect("a host");
        assert_eq!(
            (
                target.host.as_str(),
                target.username.as_str(),
                target.port,
                target.label.as_str()
            ),
            ("server", "deploy", 2222, "deploy@server:2222")
        );
        let target = draft("ssh://git@[fe80::1%eth0]:23/path")
            .target()
            .expect("an address");
        assert_eq!((target.host.as_str(), target.port), ("fe80::1%eth0", 23));
        assert_eq!(draft("::1").target().expect("an address").port, 22);
        assert_eq!(draft("box:0").target().expect_err("no port").0, Part::Host);
        let mut typed = draft("box");
        typed.port = "70000".to_owned();
        assert_eq!(typed.target().expect_err("no port").0, Part::Port);
        assert_eq!(draft(" ").target().expect_err("no host").0, Part::Host);
    }

    #[test]
    fn what_ssh_would_read_as_an_option_or_give_to_a_shell_is_refused() {
        for host in ["-oProxyCommand=x", "a b", "a;b", "$(x)", "a`b`", "a\nb"] {
            assert_eq!(
                draft(host).target().expect_err(host).0,
                Part::Host,
                "{host:?}"
            );
        }
        let with = |change: fn(&mut Draft)| {
            let mut typed = draft("box");
            change(&mut typed);
            typed.target().expect_err("refused").0
        };
        assert_eq!(with(|d| d.label = "-x".to_owned()), Part::Label);
        assert_eq!(with(|d| d.label = "..".to_owned()), Part::Label);
        assert_eq!(with(|d| d.username = "-x".to_owned()), Part::Username);
        assert_eq!(with(|d| d.username = "a'b".to_owned()), Part::Username);
        assert_eq!(with(|d| d.jump_host = "a;b".to_owned()), Part::JumpHost);
        assert_eq!(with(|d| d.jump_host = "-a".to_owned()), Part::JumpHost);
    }

    #[test]
    fn the_settings_of_a_host_become_options() {
        let mut typed = draft("box");
        typed.label = "Build".to_owned();
        typed.username = "me".to_owned();
        typed.port = "2200".to_owned();
        typed.identity_file = "~/key,1".to_owned();
        typed.jump_host = "me@bastion:22".to_owned();
        typed.proxy_command = "nc %h %p".to_owned();
        let target = typed.target().expect("a host");
        assert_eq!(
            target.ssh_options().join("|"),
            "-p|2200|-l|me|-i|~/key,1|-J|me@bastion:22|-o|ProxyCommand=nc %h %p"
        );
        assert!(
            target
                .sshfs_options()
                .contains(&"IdentityFile=~/key\\,1".to_owned())
        );
        assert_eq!(Draft::of(&target).target(), Ok(target));
        let plain = draft("box").target().expect("plain");
        assert_eq!(plain.ssh_options(), Vec::<String>::new());
    }
}
