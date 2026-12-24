//! Running `git`.

use std::fmt;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// `git` ran and refused: what it said.
    Git(String),
    /// What was asked for makes no sense.
    Invalid(String),
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(out),
            Self::Git(said) => write!(out, "git: {said}"),
            Self::Invalid(reason) => out.write_str(reason),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Variables that would make `git` work on another repository than the one it is started in.
const REDIRECTIONS: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
];

/// A `git` to ask: the one of this machine, or that of another one.
pub trait Git {
    /// What `git` printed on standard output, when it succeeded.
    ///
    /// # Errors
    ///
    /// When it cannot be run, or refuses.
    fn output(&self, directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error>;

    /// The same as text.
    ///
    /// # Errors
    ///
    /// As [`Self::output`], and when it is not UTF-8.
    fn run(&self, directory: &Path, arguments: &[&str]) -> Result<String, Error> {
        String::from_utf8(self.output(directory, arguments)?)
            .map_err(|_| Error::Invalid("git printed something that is not UTF-8".to_owned()))
    }

    /// The same for what holds the content of files, which may be in any encoding.
    ///
    /// # Errors
    ///
    /// As [`Self::output`].
    fn run_lossy(&self, directory: &Path, arguments: &[&str]) -> Result<String, Error> {
        Ok(String::from_utf8_lossy(&self.output(directory, arguments)?).into_owned())
    }
}

/// The `git` of this machine.
pub struct Local;

impl Git for Local {
    fn output(&self, directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error> {
        output_of(directory, arguments)
    }
}

/// Run `git` in a directory and return what it printed.
pub fn run(directory: &Path, arguments: &[&str]) -> Result<String, Error> {
    Local.run(directory, arguments)
}

/// The same for what holds the content of files, which may be in any encoding.
pub fn run_lossy(directory: &Path, arguments: &[&str]) -> Result<String, Error> {
    Local.run_lossy(directory, arguments)
}

/// `git`, to be run in a directory.
pub fn command(directory: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(directory)
        .stdin(Stdio::null())
        // Nobody is there to answer a question.
        .env("GIT_TERMINAL_PROMPT", "0");
    for variable in REDIRECTIONS {
        command.env_remove(variable);
    }
    command
}

fn output_of(directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error> {
    let output = command(directory).args(arguments).output()?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    Err(Error::Git(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}
