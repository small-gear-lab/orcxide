// Keeping a Codex in a terminal apart from the server Codex shares between its terminals is ported from Orca
// (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/shared/agent-launch/startup/codex-shared-server-command.ts
//   src/shared/agent-launch/startup/codex-terminal-server-isolation.ts
//   src/shared/shell/launch/agents/codex-shell-function.ts
//   src/main/codex/configuration/shared-server/codex-shared-server-probe.ts
//   src/main/codex/configuration/shared-server/codex-daemon-socket-path-guard.ts (where the socket is)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Codex since 0.157 runs its terminals as clients of one server for each `CODEX_HOME`, which keeps the hooks and
//! the life of the first of them.

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Set for a Codex that is to run a server of its own.
pub const ISOLATE_VARIABLE: &str = "ORCXIDE_CODEX_ISOLATE";

/// Runs `"$@"`, with `--no-daemon` after the program when it takes it: asked at every start, as an older Codex
/// rejects the flag. What needs the shared server is left as it is.
pub const ISOLATE_SCRIPT: &str = r#"program=$1; shift
for argument in "$@"; do
    case $argument in
        --) break ;;
        agents|queue|--no-daemon|--remote|--remote=*) exec "$program" "$@" ;;
    esac
done
case $("$program" --help </dev/null 2>/dev/null) in *--no-daemon*) set -- --no-daemon "$@" ;; esac
exec "$program" "$@""#;

/// The options with which Codex does not join the shared server.
const EMBEDDED: [&str; 14] = [
    "--no-daemon",
    "--oss",
    "--remote",
    "--profile",
    "-p",
    "--strict-config",
    "--dangerously-bypass-hook-trust",
    "--search",
    "--approve-for-me",
    "--not-so-yolo",
    "--enable",
    "--disable",
    "--config",
    "-c",
];

/// The subcommands that are not the terminal interface of the shared server.
const NOT_TERMINAL: [&str; 31] = [
    "exec",
    "e",
    "review",
    "login",
    "logout",
    "mcp",
    "plugin",
    "app-server",
    "remote-control",
    "app",
    "completion",
    "update",
    "doctor",
    "sandbox",
    "debug",
    "execpolicy",
    "apply",
    "a",
    "queue",
    "archive",
    "delete",
    "migrate-rollouts",
    "unarchive",
    "cloud",
    "cloud-tasks",
    "responses-api-proxy",
    "stdio-to-uds",
    "exec-server",
    "features",
    "tcp-tunnel",
    "help",
];

/// Options that take no value, so that the word after one may still be the subcommand.
const WITHOUT_VALUE: [&str; 4] = [
    "--dangerously-bypass-approvals-and-sandbox",
    "--yolo",
    "--no-alt-screen",
    "--worktree",
];

/// Whether a word names the program: `codex`, the launcher of npm or a binary for a platform.
fn is_codex(word: &str) -> bool {
    let name = word.rsplit('/').next().unwrap_or(word);
    matches!(name, "codex" | "codex.js" | "codex.mjs" | "codex.cjs") || name.starts_with("codex-")
}

fn is_embedded(word: &str) -> bool {
    let name = word.split_once('=').map_or(word, |(name, _)| name);
    // A short option may have its value against it, as in `-pwork`.
    let glued = (word.starts_with("-p") || word.starts_with("-c")) && word.len() > 2;
    EMBEDDED.contains(&name) || (glued && !word[2..].starts_with('-'))
}

/// Whether the program of these arguments is an interactive client of the shared server, as far as the arguments
/// say.
pub fn joins_shared_server(words: &[String]) -> bool {
    let Some(program) = words.iter().position(|word| is_codex(word)) else {
        return false;
    };
    let all = &words[program + 1..];
    let end = all
        .iter()
        .position(|word| word == "--")
        .unwrap_or(all.len());
    let arguments = &all[..end];
    // A `--` after a prompt or a value may be inside it.
    let certain = arguments
        .iter()
        .all(|w| WITHOUT_VALUE.contains(&w.as_str()));
    if !certain && all.iter().any(|word| is_embedded(word)) {
        return false;
    }
    // The first word that is no option is the subcommand, or what is asked.
    for (at, word) in arguments.iter().enumerate() {
        if word.starts_with('-') {
            continue;
        }
        if NOT_TERMINAL.contains(&word.as_str()) {
            return false;
        }
        // It may be the value of the option before it.
        let before = at.checked_sub(1).map(|at| arguments[at].as_str());
        let value = before
            .is_some_and(|b| b.starts_with('-') && !b.contains('=') && !WITHOUT_VALUE.contains(&b));
        if !value {
            return true;
        }
    }
    true
}

fn socket(home: &Path) -> PathBuf {
    // Codex makes `CODEX_HOME` canonical itself.
    let home = home.canonicalize().unwrap_or_else(|_| home.to_owned());
    home.join("app-server-control/app-server-control.sock")
}

/// Whether the shared server of `home` answers. A server that crashed leaves its socket behind, so it is asked.
pub fn is_served(home: &Path) -> bool {
    UnixStream::connect(socket(home)).is_ok()
}

/// The command that turns sharing on again, for who wants it back.
pub const ENABLE_COMMAND: &str = "codex features enable daemon_auto_start";

/// What the fix runs.
pub const DISABLE: [&str; 3] = ["features", "disable", "daemon_auto_start"];
pub const STOP: [&str; 3] = ["app-server", "daemon", "stop"];

/// Run `program` with `arguments` for the Codex of `home`; whether it did it.
pub fn run(program: &Path, arguments: &[OsString], home: &Path) -> bool {
    let child = Command::new(program)
        .args(arguments)
        .env("CODEX_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < Duration::from_secs(20) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::{ISOLATE_SCRIPT, joins_shared_server};

    #[test]
    fn a_codex_that_shares_the_server_is_told_by_its_arguments() {
        let joins = |line: &str| {
            let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
            joins_shared_server(&words)
        };
        for line in [
            "codex",
            "/usr/bin/node /opt/bin/codex.js",
            "codex resume 0f3",
            "codex --yolo fix it",
            "codex agents",
            "/x/codex-x86_64-unknown-linux-musl",
        ] {
            assert!(joins(line), "{line}");
        }
        for line in [
            "claude",
            "codex exec hello",
            "codex --yolo review",
            "codex --no-daemon",
            "codex -c model=x",
            "codex -cmodel=x",
            "codex --profile=work",
            "codex features list",
            "codex -m gpt-5.5 exec",
            "codex app-server daemon stop",
        ] {
            assert!(!joins(line), "{line}");
        }
    }

    /// What a stand-in for Codex is started with, whose help says `help`.
    fn started(help: &str, arguments: &[&str]) -> String {
        let directory = std::env::temp_dir().join(format!(
            "orcxide-isolate-{}-{}",
            std::process::id(),
            help.len()
        ));
        std::fs::create_dir_all(&directory).expect("directory");
        let program = directory.join("codex");
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = --help ] && echo '{help}' && exit\nprintf '%s|' \"$@\"\n"
        );
        crate::stand_in::write(&program, &script);
        let done = Command::new("sh")
            .args(["-c", ISOLATE_SCRIPT, "sh"])
            .arg(&program)
            .args(arguments)
            .output()
            .expect("sh");
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    #[test]
    fn a_server_of_its_own_is_asked_for_where_codex_can_have_one() {
        let new = "  --no-daemon  Run apart";
        assert_eq!(started(new, &["resume", "a b"]), "--no-daemon|resume|a b|");
        assert_eq!(started(new, &[]), "--no-daemon|");
        assert_eq!(started(new, &["agents"]), "agents|");
        assert_eq!(started(new, &["--remote=x"]), "--remote=x|");
        assert_eq!(started(new, &["--", "agents"]), "--no-daemon|--|agents|");
        // An older one would reject the flag.
        assert_eq!(started("usage", &["resume"]), "resume|");
    }
}
