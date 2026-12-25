// Asking in the window for what ssh needs follows Orca (https://github.com/stablyai/orca), commit 482c3f76:
//   src/main/ssh/authentication
//   src/renderer/src/components/ssh-authentication/SshPassphraseDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `ssh` asks its questions of this program (`SSH_ASKPASS`), which puts them to the window over a socket and prints
//! the answer. The answer is only ever in memory, in the socket and in the pipe to `ssh`.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::mpsc;
use std::thread;

use serde::{Deserialize, Serialize};

/// Names the socket of the window; this program then only answers `ssh`.
pub const SOCKET: &str = "ORCXIDE_ASKPASS";
/// Tells the questions of one attempt to connect from those of another.
const ATTEMPT: &str = "ORCXIDE_ASKPASS_ATTEMPT";

#[derive(Serialize, Deserialize)]
struct Question {
    attempt: u64,
    prompt: String,
}

/// A question of `ssh` that waits.
pub struct Asked {
    pub attempt: u64,
    pub prompt: String,
    answer: mpsc::Sender<Option<String>>,
}

impl Asked {
    /// Nothing means that it is not to be answered.
    pub fn answer(self, answer: Option<String>) {
        // `ssh` may be gone.
        let _ = self.answer.send(answer);
    }
}

/// How `ssh` is told to ask the window.
#[derive(Debug, Clone)]
pub struct Askpass {
    /// This program.
    program: PathBuf,
    socket: PathBuf,
}

impl Askpass {
    /// Listen in `directory`, which is made for this user alone.
    ///
    /// # Errors
    ///
    /// When the directory or the socket cannot be made.
    pub fn listen(
        directory: &Path,
        program: PathBuf,
    ) -> io::Result<(Self, async_channel::Receiver<Asked>)> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
        let socket = directory.join(format!("askpass-{}.sock", std::process::id()));
        match fs::remove_file(&socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(&socket)?;
        let (questions, asked) = async_channel::unbounded();
        thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let questions = questions.clone();
                thread::spawn(move || {
                    let _ = relayed(&stream, &questions);
                });
            }
        });
        Ok((Self { program, socket }, asked))
    }

    /// The variables that make `ssh`, and what starts it, ask the window, for the attempt `attempt`.
    pub fn environment(&self, attempt: u64) -> Vec<(&'static str, String)> {
        vec![
            ("SSH_ASKPASS", self.program.to_string_lossy().into_owned()),
            ("SSH_ASKPASS_REQUIRE", "force".to_owned()),
            (SOCKET, self.socket.to_string_lossy().into_owned()),
            (ATTEMPT, attempt.to_string()),
        ]
    }

    /// Where the questions are sent, for tests.
    #[cfg(test)]
    pub(crate) fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn prepare(&self, command: &mut Command, attempt: u64) {
        command.envs(self.environment(attempt));
    }
}

/// One question, from the process of `ssh` to the window and back.
fn relayed(mut stream: &UnixStream, questions: &async_channel::Sender<Asked>) -> io::Result<()> {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let question: Question = serde_json::from_str(&line)?;
    let (answer, answered) = mpsc::channel();
    let asked = Asked {
        attempt: question.attempt,
        prompt: question.prompt,
        answer,
    };
    if questions.send_blocking(asked).is_err() {
        return Ok(());
    }
    // A question that is dropped is not answered.
    let answer: Option<String> = answered.recv().unwrap_or_default();
    let mut said = serde_json::to_vec(&answer)?;
    said.push(b'\n');
    stream.write_all(&said)
}

pub fn ask(socket: &OsStr, attempt: u64, prompt: String) -> io::Result<Option<String>> {
    let mut stream = UnixStream::connect(socket)?;
    let mut said = serde_json::to_vec(&Question { attempt, prompt })?;
    said.push(b'\n');
    stream.write_all(&said)?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

/// What this program does when `ssh` runs it with a question.
pub fn answer_ssh(socket: &OsStr, prompt: String) -> ExitCode {
    let attempt = std::env::var(ATTEMPT).ok();
    let attempt = attempt.and_then(|text| text.parse().ok()).unwrap_or(0);
    match ask(socket, attempt, prompt) {
        Ok(Some(answer)) if writeln!(io::stdout(), "{answer}").is_ok() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
