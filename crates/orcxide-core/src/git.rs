//! Running `git`.

use std::fmt;
use std::fs;
use std::io::{self, Write as _};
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

/// The largest file that is shown, in bytes.
pub const LARGEST_SHOWN: u64 = 1024 * 1024;

/// A `git` to ask: the one of this machine, or that of another one.
pub trait Git {
    /// Whether it runs on this computer.
    fn is_local(&self) -> bool {
        false
    }

    /// Whether what is being made with it is to be given up.
    fn cancelled(&self) -> bool {
        false
    }

    /// What `git` printed on standard output, when it succeeded.
    ///
    /// # Errors
    ///
    /// When it cannot be run, or refuses.
    fn output(&self, directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error>;

    /// The content of a file there that is small enough to be shown; none for another, or for a link.
    ///
    /// # Errors
    ///
    /// When the machine cannot be asked.
    fn content(&self, file: &Path) -> Result<Option<Vec<u8>>, Error>;

    /// The same of one that is text in UTF-8.
    ///
    /// # Errors
    ///
    /// As [`Self::content`].
    fn text(&self, file: &Path) -> Result<Option<String>, Error> {
        Ok(self.content(file)?.and_then(as_text))
    }

    /// Whether the lines of files that git does not know yet are counted, which reads each of them.
    fn counts_new_files(&self) -> bool {
        true
    }

    /// The same as text.
    ///
    /// # Errors
    ///
    /// As [`Self::output`], and when it is not UTF-8.
    fn run(&self, directory: &Path, arguments: &[&str]) -> Result<String, Error> {
        String::from_utf8(self.output(directory, arguments)?).map_err(|_| {
            Error::Invalid(crate::words::said(
                "git printed something that is not UTF-8",
                &[],
            ))
        })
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
    fn is_local(&self) -> bool {
        true
    }

    fn output(&self, directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error> {
        output_of(directory, arguments)
    }

    fn content(&self, file: &Path) -> Result<Option<Vec<u8>>, Error> {
        let shown = fs::symlink_metadata(file)
            .is_ok_and(|found| found.is_file() && found.len() <= LARGEST_SHOWN);
        if !shown {
            return Ok(None);
        }
        Ok(fs::read(file).ok())
    }
}

/// The content as text, when it is that.
#[must_use]
pub fn as_text(content: Vec<u8>) -> Option<String> {
    String::from_utf8(content)
        .ok()
        .filter(|text| !text.contains('\0'))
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

/// Run `git` for what runs hooks. A refusal tells both of its outputs, as a hook writes to either.
pub fn run_telling(directory: &Path, arguments: &[&str]) -> Result<(), Error> {
    let output = command(directory).args(arguments).output()?;
    if output.status.success() {
        return Ok(());
    }
    let said = [&output.stdout, &output.stderr]
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    Err(Error::Git(said.join("\n")))
}

/// The patch from what `file` holds to `text`, with `name` for both, empty when they are the same.
///
/// # Errors
///
/// When `git` cannot be run or cannot read the file.
pub fn compare_with(file: &Path, name: &str, text: &str) -> Result<String, Error> {
    let directory = file
        .parent()
        .ok_or_else(|| Error::Invalid(crate::words::said("no directory", &[])))?;
    let mut child = command(directory)
        .args([
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--",
        ])
        .arg(file)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut into) = child.stdin.take() {
        into.write_all(text.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    // It ends with 1 when the two differ.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(Error::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let patch = String::from_utf8_lossy(&output.stdout);
    Ok(patch
        .find("\n@@")
        .map_or_default(|at| format!("--- a/{name}\n+++ b/{name}{}", &patch[at..])))
}
