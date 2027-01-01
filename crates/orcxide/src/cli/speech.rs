//! `orcxide speech openai-key`: the key that dictation by `OpenAI` uses, kept in the keyring.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35e: `src/cli/specs/speech.ts`,
//! `src/cli/speech/speech.ts` and `src/cli/arguments/stdin-api-key.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::ffi::OsStr;
use std::io::{IsTerminal as _, Read as _};

use orcxide_core::SecretTools;
use serde_json::json;

use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};

const MAX_LENGTH: usize = 1024;

/// Under what the window keeps it too.
fn kept() -> [(&'static str, &'static OsStr); 1] {
    [("kind", OsStr::new("speech-openai"))]
}

pub const SPECS: &[Spec] = &[
    Spec {
        path: "speech openai-key status",
        summary: "Show whether this host has an OpenAI key for cloud voice dictation",
        usage: "speech openai-key status [--json]",
        run: |_| Ok(status(&SecretTools::default())),
        ..SPEC
    },
    Spec {
        path: "speech openai-key set",
        summary: "Save the OpenAI key cloud voice dictation uses on this host, read from stdin",
        usage: "speech openai-key set [--force] [--json] < key-file",
        flags: "force",
        switches: "force",
        notes: &[
            "Reads the key from stdin so it never lands in shell history or a process list.",
            "--force replaces a key that is saved.",
        ],
        examples: &["printf %s \"$OPENAI_API_KEY\" | orcxide speech openai-key set"],
        run: |call| set(call, &SecretTools::default(), &from_stdin()?),
        ..SPEC
    },
    Spec {
        path: "speech openai-key clear",
        summary: "Remove the OpenAI key cloud voice dictation uses on this host",
        usage: "speech openai-key clear [--force] [--json]",
        flags: "force",
        switches: "force",
        run: |call| clear(call, &SecretTools::default()),
        ..SPEC
    },
];

fn from_stdin() -> Result<String, Failure> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(Failure::argument(
            "Pipe the key on stdin, e.g. printf %s \"$OPENAI_API_KEY\" | orcxide speech openai-key set",
        ));
    }
    let mut text = String::new();
    stdin
        .lock()
        .take(MAX_LENGTH as u64 * 4 + 1)
        .read_to_string(&mut text)
        .map_err(|error| Failure::argument(error.to_string()))?;
    Ok(text)
}

/// The key of what came on stdin.
fn key(text: &str) -> Result<&str, Failure> {
    let key = text.trim();
    if key.is_empty() {
        return Err(Failure::argument("No key on stdin"));
    }
    if key.len() > MAX_LENGTH {
        return Err(Failure::argument("That is too long to be an OpenAI key"));
    }
    // A provider would echo such a value back in its header error.
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Failure::argument(
            "That is not an OpenAI key: it has spaces or line breaks inside",
        ));
    }
    Ok(key)
}

fn there(secrets: &SecretTools) -> bool {
    secrets
        .lookup_entry(&kept())
        .is_ok_and(|key| !key.is_empty())
}

fn told(configured: bool) -> Reply {
    let text = if configured {
        "OpenAI key saved on this host."
    } else {
        "No OpenAI key for voice dictation on this host."
    };
    Reply {
        result: json!({ "configured": configured }),
        text: text.to_owned(),
    }
}

fn status(secrets: &SecretTools) -> Reply {
    told(there(secrets))
}

fn set(call: &Call, secrets: &SecretTools, given: &str) -> Result<Reply, Failure> {
    let key = key(given)?;
    if there(secrets) {
        confirmed(call, "the OpenAI key saved on this host")?;
    }
    secrets
        .store_entry("orcxide: OpenAI transcription", &kept(), key)
        .map_err(Failure::runtime)?;
    Ok(told(true))
}

fn clear(call: &Call, secrets: &SecretTools) -> Result<Reply, Failure> {
    if there(secrets) {
        confirmed(
            call,
            "the saved OpenAI key; dictation with OpenAI stops until one is saved again",
        )?;
        secrets.clear_entry(&kept()).map_err(Failure::runtime)?;
    }
    Ok(told(false))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use orcxide_core::SecretTools;

    use super::{clear, set, status};
    use crate::cli::orca::test_call;

    #[test]
    fn the_key_is_replaced_or_removed_only_with_force() {
        let root = crate::speech::tests::tempfile_directory("speech-cli");
        let keyring = root.join("secret-tool");
        crate::stand_in::write(
            &keyring,
            "#!/bin/sh\nkept=$(dirname \"$0\")/kept\ncase $1 in store) cat > \"$kept\" ;; \
             lookup) cat \"$kept\" ;; clear) rm -f \"$kept\" ;; esac\n",
        );
        let secrets = SecretTools {
            secret_tool: keyring,
            ..SecretTools::default()
        };
        let call = |command, words: &[&str]| test_call(command, Path::new("."), words);
        let (set_it, forced) = (
            call("speech openai-key set", &[]),
            call("speech openai-key set", &["--force"]),
        );
        let configured = || status(&secrets).result["configured"] == true;
        assert!(!configured());
        assert!(set(&set_it, &secrets, "two words").is_err());
        assert!(set(&set_it, &secrets, "first\n").is_ok());
        assert!(set(&set_it, &secrets, "second").is_err());
        assert!(set(&forced, &secrets, "second").is_ok());
        let refused = clear(&call("speech openai-key clear", &[]), &secrets);
        assert!(refused.is_err_and(|f| f.message.contains("the saved OpenAI key")));
        assert!(configured());
        assert!(clear(&call("speech openai-key clear", &["--force"]), &secrets).is_ok());
        assert!(!configured());
        let _ = std::fs::remove_dir_all(root);
    }
}
