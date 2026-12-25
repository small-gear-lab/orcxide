//! `orcxide host ...` and `orcxide window ...`: this machine, the SSH hosts and the window that is open.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 482c3f763: `src/cli/specs/environment.ts`,
//! `src/cli/specs/window.ts`, `src/cli/hosts/host-format.ts` and `src/cli/windows/window-commands.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::os::unix::net::UnixStream;
use std::path::Path;

use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec};
use crate::config::Config;
use crate::requests::Asked;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "host name",
        summary: "Show the name of this computer",
        usage: "host name [--json]",
        notes: &["orcxide has no clients that a name could be told to, so --name is not there."],
        run: |_| Ok(name(&computer())),
        ..SPEC
    },
    Spec {
        path: "host list",
        summary: "List the machines orcxide can target, and how to name each one",
        usage: "host list [--json]",
        notes: &[
            "This machine and the SSH hosts of the configuration. Whether a host is connected is known to the window only.",
        ],
        run: |_| {
            let config = Config::load().map_err(Failure::runtime)?;
            let mut targets: Vec<String> = config.ssh_hosts.into_iter().map(|h| h.label).collect();
            targets.extend(config.remotes.into_iter().map(|remote| remote.host));
            Ok(hosts(&computer(), targets))
        },
        ..SPEC
    },
    Spec {
        path: "window list",
        summary: "List open orcxide windows",
        usage: "window list [--json]",
        notes: &["orcxide has one window, `main`."],
        run: |_| Ok(windows(crate::requests::socket().as_deref())),
        ..SPEC
    },
    Spec {
        path: "window focus",
        summary: "Focus the orcxide window",
        usage: "window focus <window> [--json]",
        flags: "window",
        positional: &["window"],
        notes: &["Accepts \"main\" or the title from `orcxide window list`."],
        examples: &["orcxide window focus main"],
        run: |call| focus(crate::requests::socket().as_deref(), call),
        ..SPEC
    },
];

fn computer() -> String {
    let said = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let said = said.trim();
    let name = if said.is_empty() { "unknown" } else { said };
    name.to_owned()
}

fn name(computer: &str) -> Reply {
    Reply {
        result: json!({"machineName": computer, "platform": std::env::consts::OS}),
        text: format!("{computer} ({})", std::env::consts::OS),
    }
}

fn hosts(computer: &str, mut targets: Vec<String>) -> Reply {
    targets.sort();
    targets.dedup();
    let platform = std::env::consts::OS;
    let mut text = format!(
        "{:<11} this machine ({computer})  {platform}    ->  local",
        "local"
    );
    let mut records: Vec<Value> = vec![json!({"kind": "local", "name": "this machine",
        "id": "local", "selector": "local", "platform": platform, "machineName": computer})];
    for target in targets {
        let selector = format!("ssh:{target}");
        let _ = write!(
            text,
            "\n{:<11} {target}  platform unknown  connection unknown  ->  {selector}",
            "ssh target"
        );
        records.push(json!({"kind": "ssh", "name": target, "id": selector,
            "selector": selector}));
    }
    Reply {
        result: json!({"hosts": records}),
        text,
    }
}

/// Whether a window listens.
fn open(socket: Option<&Path>) -> bool {
    socket.is_some_and(|socket| UnixStream::connect(socket).is_ok())
}

fn windows(socket: Option<&Path>) -> Reply {
    if !open(socket) {
        return Reply {
            result: json!({"windows": []}),
            text: "No open windows.".to_owned(),
        };
    }
    Reply {
        result: json!({"windows": [{"windowKey": "main", "kind": "main", "title": "orcxide",
            "live": true}]}),
        text: "  main  main       orcxide".to_owned(),
    }
}

fn focus(socket: Option<&Path>, call: &Call) -> Result<Reply, Failure> {
    let wanted = call.required("window")?.trim();
    let missing = || {
        Failure::new(
            "window_not_found",
            format!("Window not found: {wanted}. Run `orcxide window list` to see open windows."),
        )
    };
    if !["main", "orcxide"].contains(&wanted.to_lowercase().as_str()) {
        return Err(missing());
    }
    let socket = socket.ok_or_else(missing)?;
    crate::requests::tell(socket, &Asked::Front).map_err(|_| missing())?;
    Ok(Reply {
        result: json!({"focused": true, "windowKey": "main", "title": "orcxide"}),
        text: "Focused window: orcxide (main)".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::orca::test_call;
    use super::*;

    #[test]
    fn the_hosts_and_the_window_are_told() {
        let said = hosts("desk", vec!["b".to_owned(), "a".to_owned(), "a".to_owned()]);
        assert_eq!(said.text.lines().count(), 3, "{}", said.text);
        assert!(said.text.ends_with("->  ssh:b"), "{}", said.text);
        assert!(name("desk").text.starts_with("desk ("));

        let root = std::env::temp_dir().join(format!("orcxide-window-{}", std::process::id()));
        let socket = root.join("window.sock");
        assert_eq!(windows(Some(&socket)).text, "No open windows.");
        let call = test_call("window focus", &root, &["main"]);
        assert!(focus(Some(&socket), &call).is_err());
        let listener = crate::requests::listen(&socket).expect("listen");
        assert!(windows(Some(&socket)).text.contains("orcxide"));
        focus(Some(&socket), &call).expect("focused");
        assert!(crate::requests::take(&listener).contains(&Asked::Front));
        let other = test_call("window focus", &root, &["other"]);
        assert!(focus(Some(&socket), &other).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
