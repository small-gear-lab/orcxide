//! `orcxide terminal-daemon status|restart`: the process that keeps the terminals.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b: `src/cli/specs/terminal-daemon.ts` and
//! `src/cli/terminals/terminal-daemon.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec};
use crate::service::Service;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "terminal-daemon status",
        summary: "Report whether the terminal daemon is running and whether it still has its program files",
        usage: "terminal-daemon status [--json]",
        notes: &[
            "The daemon is reported live, exited, or unverifiable. orcxide starts a new daemon with the next terminal after one exits, so exited between a crash and that terminal is expected.",
            "On Linux AppImage, a daemon started by an earlier orcxide can outlive the files it runs from. orcxide keeps it so its terminals keep running until it is restarted.",
        ],
        examples: &["orcxide terminal-daemon status --json"],
        run: |_| Ok(status(&read(&service()?))),
        ..SPEC
    },
    Spec {
        path: "terminal-daemon restart",
        summary: "Restart a terminal daemon whose program files are gone",
        usage: "terminal-daemon restart --yes [--json]",
        flags: "yes",
        switches: "yes",
        notes: &[
            "Restarting ENDS every process running in its terminals. Agents that support resume can be resumed afterwards; shells and other jobs must be started again.",
        ],
        examples: &["orcxide terminal-daemon restart --yes"],
        run: restart,
        ..SPEC
    },
];

fn service() -> Result<Service, Failure> {
    Service::of_user().ok_or_else(|| {
        Failure::runtime("no directory for the daemon: set XDG_RUNTIME_DIR".to_owned())
    })
}

/// What can be told of the daemon.
struct Daemon {
    verdict: &'static str,
    pid: Option<i32>,
    detail: String,
    /// Its program is no longer where it was started from.
    severed: bool,
    sessions: Option<usize>,
}

fn read(service: &Service) -> Daemon {
    let pid = service.pid();
    let sessions = service.terminals().ok().map(|sessions| sessions.len());
    let (verdict, detail) = match (pid, sessions) {
        (None, _) => ("exited", "nothing listens on its socket".to_owned()),
        (Some(_), Some(count)) => ("live", format!("it answers and has {}", terminals(count))),
        (Some(_), None) => (
            "unverifiable",
            "something listens on its socket but does not answer".to_owned(),
        ),
    };
    let severed = pid.is_some_and(|pid| gone(Path::new(&format!("/proc/{pid}/exe"))));
    Daemon {
        verdict,
        pid,
        detail,
        severed,
        sessions,
    }
}

/// Whether the program that `link` of a process points to is no longer there. One that was replaced is.
fn gone(link: &Path) -> bool {
    std::fs::read_link(link).is_ok_and(|program| {
        let said = program.to_string_lossy();
        let path = said.strip_suffix(" (deleted)").unwrap_or(&said);
        !Path::new(path).exists()
    })
}

fn terminals(count: usize) -> String {
    let s = if count == 1 { "" } else { "s" };
    format!("{count} running terminal{s}")
}

fn sessions_of(daemon: &Daemon) -> String {
    daemon.sessions.map_or_else(
        || "an unknown number of running terminals".to_owned(),
        terminals,
    )
}

fn record(daemon: &Daemon) -> Value {
    let severed = daemon
        .severed
        .then(|| json!({"pid": daemon.pid, "liveSessionCount": daemon.sessions}));
    json!({"severed": severed, "daemon": {"verdict": daemon.verdict, "pid": daemon.pid,
        "detail": daemon.detail}})
}

fn status(daemon: &Daemon) -> Reply {
    let pid = daemon.pid.map_or_default(|pid| format!(" (pid {pid})"));
    let mut lines = vec![format!(
        "Terminal daemon: {}{pid} — {}.",
        daemon.verdict, daemon.detail
    )];
    if daemon.severed && daemon.verdict != "exited" {
        let severed = [
            format!(
                "Terminal daemon PID {} is running without its program files (the AppImage it started from is gone).",
                daemon.pid.unwrap_or_default()
            ),
            format!(
                "It still hosts {}. New terminals are not kept across restarts until it is restarted.",
                sessions_of(daemon)
            ),
            "Restarting ENDS those processes. Agents that support resume can be resumed afterwards; shells and other jobs cannot.".to_owned(),
            "Run `orcxide terminal-daemon restart --yes` when your agents are idle.".to_owned(),
        ];
        lines.splice(0..0, severed);
    }
    Reply {
        result: record(daemon),
        text: lines.join("\n"),
    }
}

fn restart(call: &Call) -> Result<Reply, Failure> {
    let service = service()?;
    let daemon = read(&service);
    if !daemon.severed {
        return Ok(Reply {
            result: record(&daemon),
            text: "The terminal daemon has its program files; nothing to restart.".to_owned(),
        });
    }
    if !call.has("yes") {
        return Err(Failure::new(
            "confirmation_required",
            format!(
                "Restarting the terminal daemon ends {}. Re-run with --yes to confirm.",
                sessions_of(&daemon)
            ),
        ));
    }
    if service.pid() != daemon.pid {
        return Ok(Reply {
            result: json!({"status": "refused", "reason": "replaced"}),
            text: "The terminal daemon was already replaced; nothing was stopped.".to_owned(),
        });
    }
    service.stop().map_err(Failure::runtime)?;
    service.connect().map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"status": "restarted", "killedCount": daemon.sessions}),
        text: format!(
            "Restarted the terminal daemon; ended {}.",
            sessions_of(&daemon)
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::{Daemon, gone, status};

    #[test]
    fn a_daemon_without_its_program_is_told_apart() {
        let root = std::env::temp_dir().join(format!("orcxide-severed-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let link = root.join("exe");
        std::os::unix::fs::symlink(root.join("orcxide (deleted)"), &link).expect("link");
        assert!(gone(&link));
        // One that was replaced in place is there.
        std::fs::write(root.join("orcxide"), "").expect("write");
        assert!(!gone(&link));
        let _ = std::fs::remove_dir_all(&root);

        let daemon = Daemon {
            verdict: "live",
            pid: Some(7),
            detail: "it answers".to_owned(),
            severed: true,
            sessions: Some(1),
        };
        let said = status(&daemon).text;
        assert!(
            said.contains("PID 7 is running without its program files"),
            "{said}"
        );
        assert!(said.contains("1 running terminal."), "{said}");
        assert!(
            said.ends_with("Terminal daemon: live (pid 7) — it answers."),
            "{said}"
        );
    }
}
