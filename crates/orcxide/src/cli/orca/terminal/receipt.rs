//! What `terminal send` keeps of a prompt, so that running it again after a lost reply does not send it twice.
//!
//! Follows Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6: `src/cli/specs/terminal-send.ts` and
//! `src/cli/runtime/connection/terminal-prompt-mutation-recovery.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::super::Failure;

/// A prompt that was sent to a terminal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Receipt {
    pub request: String,
    /// Each terminal has a number of its own, which no later one takes.
    pub session: u64,
    pub text: String,
    /// What the agent reported before the prompt, and when it had written that.
    pub before: (String, Option<SystemTime>),
}

/// Where the receipts are, which only the user can read.
pub fn directory() -> Result<PathBuf, Failure> {
    let runtime = orcxide_protocol::runtime_directory()
        .ok_or_else(|| Failure::runtime("there is no runtime directory"))?;
    Ok(runtime.path().join("terminal-sends"))
}

fn file(directory: &Path, request: &str) -> Result<PathBuf, Failure> {
    let plain = !request.is_empty()
        && request
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain {
        return Err(Failure::argument(format!("{request:?} is no request ID.")));
    }
    Ok(directory.join(request))
}

pub fn keep(directory: &Path, receipt: &Receipt) -> Result<(), Failure> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .map_err(Failure::runtime)?;
    let text = serde_json::to_vec(receipt).map_err(Failure::runtime)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file(directory, &receipt.request)?)
        .and_then(|mut file| file.write_all(&text))
        .map_err(Failure::runtime)
}

/// The receipt of `request`, as long as it sent this text to this terminal.
pub fn earlier(
    directory: &Path,
    request: &str,
    session: u64,
    text: &str,
) -> Result<Receipt, Failure> {
    let kept = fs::read(file(directory, request)?)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .ok_or_else(|| {
            Failure::new(
                "request_not_found",
                format!("There is no receipt for {request}. Nothing was sent."),
            )
        })?;
    if kept.session != session || kept.text != text {
        return Err(Failure::argument(
            "That request sent something else, or to another terminal. Nothing was sent.",
        ));
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_replayed_only_for_what_it_sent() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-terminal-receipts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        let receipt = Receipt {
            request: "req-1".to_owned(),
            session: 3,
            text: "go on".to_owned(),
            before: ("done".to_owned(), None),
        };
        assert!(keep(&directory, &receipt).is_ok());
        assert_eq!(earlier(&directory, "req-1", 3, "go on").ok(), Some(receipt));
        for (request, session, text) in [
            ("req-2", 3, "go on"),
            ("req-1", 4, "go on"),
            ("req-1", 3, "stop"),
            ("../req-1", 3, "go on"),
        ] {
            assert!(earlier(&directory, request, session, text).is_err());
        }
        let _ = fs::remove_dir_all(&directory);
    }
}
