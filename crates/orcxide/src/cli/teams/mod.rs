//! `orcxide claude-teams`: Claude Code with Agent Teams, whose teammates are terminals beside it.
//!
//! Claude Code makes the panes of its teammates with `tmux`. Here the command stays while Claude Code runs, serves
//! the team on a socket, and puts a `tmux` on the PATH that passes the calls to it. Nothing is written into the
//! configuration of Claude Code.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/main/runtime/terminal/agent-teams/claude-agent-teams-service.ts`,
//! `src/shared/agent-launch/startup/claude-agent-teams-shim-env.ts`, `src/cli/specs/core.ts` and
//! `src/cli/handlers/cli-lifecycle-handlers.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod team;
mod tmux;

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

use orcxide_protocol::SessionId;
use orcxide_terminal::SpawnOptions;
use serde::{Deserialize, Serialize};

use self::team::{LEADER, Side, Start, Team, Terminals};
use super::orca::{older, terminal};
use super::terminal::SIZE;
use crate::backend::{Backend, Client};
use crate::requests::{self, Asked};

/// The words of the command that the stand-in runs.
pub const SHIM_COMMAND: &str = "agent-teams-tmux";

const SOCKET_VARIABLE: &str = "ORCXIDE_AGENT_TEAMS_SOCKET";
const TOKEN_VARIABLE: &str = "ORCXIDE_AGENT_TEAMS_TOKEN";
const BIN_VARIABLE: &str = "ORCXIDE_AGENT_TEAMS_SHIM_BIN";

/// The `tmux` that Claude Code finds: it passes every call to this program.
const SHIM: &str = r#"#!/usr/bin/env sh
set -eu
orcxide_bin="${ORCXIDE_AGENT_TEAMS_SHIM_BIN:-}"
case "$orcxide_bin" in
  /*) ;;
  *)
    echo "orcxide tmux shim: ORCXIDE_AGENT_TEAMS_SHIM_BIN must be an absolute path" >&2
    exit 127
    ;;
esac
exec "$orcxide_bin" agent-teams-tmux "$@"
"#;

#[derive(Serialize, Deserialize)]
struct Call {
    token: String,
    pane: String,
    directory: PathBuf,
    words: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
struct Answer {
    stdout: String,
    stderr: String,
    code: u8,
}

/// What a team is started with.
struct Setup {
    client: Client,
    leader: SessionId,
    window: PathBuf,
    /// A directory of this team alone, for its socket and its stand-in.
    directory: PathBuf,
    /// This program.
    program: PathBuf,
    claude: PathBuf,
    path: String,
    shell: String,
}

/// The terminals of the daemon, shown by the window.
struct Shown {
    client: Client,
    window: PathBuf,
    shell: String,
}

impl Shown {
    fn attach(&self, session: SessionId) -> Result<orcxide_terminal::Session, String> {
        let (session, _events) = self
            .client
            .attach(session, SIZE)
            .map_err(|error| error.to_string())?;
        Ok(session)
    }
}

impl Terminals for Shown {
    fn split(&mut self, from: SessionId, side: Side, start: Start) -> Result<SessionId, String> {
        // A shell that is not a login shell, so that the PATH with the stand-in stays.
        let command = if start.command.is_empty() {
            (self.shell.clone(), Vec::new())
        } else {
            let script = format!("{}\nexec \"{}\"", start.command, self.shell);
            (self.shell.clone(), vec!["-c".to_owned(), script])
        };
        let options = SpawnOptions {
            environment: start.environment,
            command: Some(command),
            working_directory: Some(start.directory),
        };
        let ((mut session, _events), id) = self
            .client
            .spawn(options, None, SIZE)
            .map_err(|error| error.to_string())?;
        let asked = Asked::Split {
            beside: from,
            below: side == Side::Below,
            session: id,
        };
        if let Err(error) = requests::tell(&self.window, &asked) {
            // A pane that nothing shows would run unseen.
            session.close();
            return Err(error);
        }
        Ok(id)
    }

    fn send(&mut self, session: SessionId, text: &str) -> Result<(), String> {
        self.attach(session)?.input(text.as_bytes().to_vec());
        self.client.sessions().map_err(|error| error.to_string())?;
        Ok(())
    }

    fn read(&mut self, session: SessionId) -> Result<Vec<String>, String> {
        older::terminal_lines(&self.client, session)
    }

    fn focus(&mut self, session: SessionId) -> Result<(), String> {
        requests::tell(&self.window, &Asked::Focus(session))
    }

    fn close(&mut self, session: SessionId) -> Result<(), String> {
        self.attach(session)?.close();
        self.client.sessions().map_err(|error| error.to_string())?;
        Ok(())
    }

    fn is_running(&mut self, session: SessionId) -> bool {
        self.client
            .terminals()
            .is_ok_and(|all| all.iter().any(|terminal| terminal.session == session))
    }
}

/// Sixteen bytes that nothing else can guess.
fn secret() -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

/// What the panes of the team get: the stand-in first on the PATH, and what makes Claude Code use it.
fn environment(setup: &Setup, shims: &Path, socket: &Path, token: &str) -> Vec<(String, String)> {
    let team = &token[..8];
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let color = std::env::var("COLORTERM").unwrap_or_else(|_| "truecolor".to_owned());
    [
        ("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", "1".to_owned()),
        ("PATH", format!("{}:{}", text(shims), setup.path)),
        // tmux is only named: nothing is read or written there.
        (
            "TMUX",
            format!("/tmp/orcxide-claude-agent-teams/{team},0,1"),
        ),
        ("TERM", "screen-256color".to_owned()),
        ("COLORTERM", color),
        (SOCKET_VARIABLE, text(socket)),
        (TOKEN_VARIABLE, token.to_owned()),
        (BIN_VARIABLE, text(&setup.program)),
    ]
    .map(|(name, value)| (name.to_owned(), value))
    .into()
}

/// The arguments of `claude`: teammates in panes unless something else was asked for.
fn arguments(given: &[String]) -> Vec<String> {
    let chosen = given
        .iter()
        .any(|word| word == "--teammate-mode" || word.starts_with("--teammate-mode="));
    let mut arguments = Vec::new();
    if !chosen {
        arguments.extend(["--teammate-mode".to_owned(), "auto".to_owned()]);
    }
    arguments.extend_from_slice(given);
    arguments
}

/// Answer the calls of the stand-in, one at a time.
fn serve(listener: &UnixListener, token: &str, team: &mut Team, terminals: &mut Shown) {
    for stream in listener.incoming().filter_map(Result::ok) {
        // A caller that goes away is not waited for.
        let _ = answer(stream, token, team, terminals);
    }
}

fn answer(
    mut stream: UnixStream,
    token: &str,
    team: &mut Team,
    terminals: &mut Shown,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut said = Vec::new();
    (&stream).take(1 << 20).read_to_end(&mut said)?;
    let call: Call = serde_json::from_slice(&said)?;
    let done = if call.token == token {
        team.dispatch(&call.words, &call.pane, &call.directory, terminals)
    } else {
        Err("invalid team token".to_owned())
    };
    let answer = match done {
        Ok(stdout) => Answer {
            stdout,
            ..Answer::default()
        },
        Err(error) => Answer {
            stderr: format!("tmux: {error}\n"),
            code: 1,
            ..Answer::default()
        },
    };
    stream.write_all(&serde_json::to_vec(&answer)?)
}

/// Run Claude Code as the leader of a team, and serve the team while it runs.
fn lead(setup: Setup, given: &[String]) -> Result<ExitCode, String> {
    let failed = |error: io::Error| format!("cannot start the team: {error}");
    let shims = setup.directory.join("bin");
    let mut private = fs::DirBuilder::new();
    private.recursive(true).mode(0o700);
    private.create(&shims).map_err(failed)?;
    let shim = shims.join("tmux");
    fs::write(&shim, SHIM).map_err(failed)?;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).map_err(failed)?;
    let socket = setup.directory.join("team.sock");
    let listener = UnixListener::bind(&socket).map_err(failed)?;
    let token = secret().map_err(failed)?;

    let environment = environment(&setup, &shims, &socket, &token);
    let mut theirs = environment.clone();
    // The panes of teammates report nothing: the status of the leader is not theirs to write.
    theirs.push((orcxide_protocol::STATUS_VARIABLE.to_owned(), String::new()));
    theirs.push((crate::status::CHAT_VARIABLE.to_owned(), String::new()));
    if let Ok(account) = std::env::var("CLAUDE_CONFIG_DIR") {
        theirs.push(("CLAUDE_CONFIG_DIR".to_owned(), account));
    }
    let mut team = Team::new(setup.leader, setup.shell.clone(), theirs);
    let mut terminals = Shown {
        client: setup.client,
        window: setup.window,
        shell: setup.shell,
    };
    thread::spawn(move || serve(&listener, &token, &mut team, &mut terminals));

    let status = Command::new(&setup.claude)
        .args(arguments(given))
        .envs(environment)
        .env("TMUX_PANE", LEADER)
        .env_remove("TERM_PROGRAM")
        .status();
    let _ = fs::remove_dir_all(&setup.directory);
    let status = status.map_err(|error| format!("cannot run claude: {error}"))?;
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}

fn setup() -> Result<Setup, String> {
    let variable = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let leader = variable("ORCXIDE_TERMINAL_HANDLE")
        .and_then(|handle| terminal::number(&handle))
        .ok_or("claude-teams must be run inside an orcxide terminal.")?;
    let runtime = orcxide_protocol::runtime_directory().ok_or("there is no runtime directory")?;
    let window = requests::socket().ok_or("there is no runtime directory")?;
    let path = variable("PATH").unwrap_or_default();
    let claude = orcxide_core::find_command("claude", path.as_ref())
        .ok_or("claude is not found on the PATH")?;
    Ok(Setup {
        client: Backend::daemon()?,
        leader,
        window,
        directory: runtime.path().join(format!("teams-{}", std::process::id())),
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        claude,
        path,
        shell: variable("SHELL").unwrap_or_else(|| "/bin/sh".to_owned()),
    })
}

fn told(done: Result<ExitCode, String>) -> ExitCode {
    done.unwrap_or_else(|error| {
        eprintln!("orcxide: {error}");
        ExitCode::FAILURE
    })
}

/// `orcxide claude-teams [claude args...]`: every argument is for `claude`.
pub fn launch(given: &[String]) -> ExitCode {
    told(setup().and_then(|setup| lead(setup, given)))
}

/// Ask the team of `socket`.
fn ask(socket: &Path, call: &Call) -> io::Result<Answer> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(&serde_json::to_vec(call)?)?;
    stream.shutdown(Shutdown::Write)?;
    let mut said = Vec::new();
    stream.read_to_end(&mut said)?;
    Ok(serde_json::from_slice(&said)?)
}

/// `orcxide agent-teams-tmux ...`: what the stand-in runs.
pub fn shim(words: &[String]) -> ExitCode {
    let variable = |name: &str| std::env::var(name).unwrap_or_default();
    let call = Call {
        token: variable(TOKEN_VARIABLE),
        pane: std::env::var("TMUX_PANE").unwrap_or_else(|_| LEADER.to_owned()),
        directory: std::env::current_dir().unwrap_or_default(),
        words: words.to_vec(),
    };
    let answer = ask(Path::new(&variable(SOCKET_VARIABLE)), &call).unwrap_or_else(|_| Answer {
        stderr: "tmux: the team has ended\n".to_owned(),
        code: 1,
        ..Answer::default()
    });
    print!("{}", answer.stdout);
    eprint!("{}", answer.stderr);
    ExitCode::from(answer.code)
}

#[cfg(test)]
mod tests;
