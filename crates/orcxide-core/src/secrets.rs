// The secrets of a project follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/project/secrets/project-secret-types.ts
//   src/main/credentials/project-secrets/project-secret-resolver.ts
//   src/main/credentials/project-secrets/project-runtime-secret-env.ts
//   src/main/credentials/project-secrets/onepassword-secret-provider.ts
//   src/main/credentials/project-secrets/aws-secrets-manager-provider.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The secrets of a project: what is kept of one is its name and where its value is. A value that was typed is kept in
//! the keyring of the desktop, through `secret-tool`, which gets it on its input. No value is written to a file of
//! orcxide, to a log or to a command line.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::env_name_is_valid;

/// How long a terminal waits for the secrets of its project, as in Orca. What takes longer is left out of it.
const TERMINAL_WAIT: Duration = Duration::from_millis(3_500);
const KEYRING_TIME: Duration = Duration::from_secs(30);
const OP_TIME: Duration = Duration::from_secs(45);
const AWS_TIME: Duration = Duration::from_secs(20);
/// How long what another service gave is used again, so that it does not ask to sign in for each terminal.
const KEPT_FOR: Duration = Duration::from_mins(5);

/// Names that would change how programs run; no secret takes them.
const RESERVED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "SHELL",
    "TERM",
    "PWD",
    "OLDPWD",
    "TMPDIR",
    "NODE_OPTIONS",
    "NODE_PATH",
    "IFS",
    "ENV",
    "BASH_ENV",
    "PROMPT_COMMAND",
    "ZDOTDIR",
    "GIT_SSH_COMMAND",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "PYTHONPATH",
    "RUBYOPT",
    "PERL5OPT",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "ANTHROPIC_BASE_URL",
    "OPENAI_BASE_URL",
];

const RESERVED_STARTS: &[&str] = &[
    "ORCA_",
    "ORCXIDE_",
    "LD_",
    "DYLD_",
    "ELECTRON_",
    "NPM_CONFIG_",
];

/// Whether a secret can have this name.
#[must_use]
pub fn secret_name_is_allowed(name: &str) -> bool {
    let upper = name.to_uppercase();
    env_name_is_valid(name)
        && !RESERVED.contains(&upper.as_str())
        && !RESERVED_STARTS.iter().any(|start| upper.starts_with(start))
}

/// Where the value of a secret is. Nothing of this is the value.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SecretSource {
    /// Typed, and kept in the keyring.
    Value,
    AwsSecretsManager {
        secret_id: String,
        #[serde(default)]
        json_key: String,
        #[serde(default)]
        region: String,
        #[serde(default)]
        profile: String,
    },
    #[serde(rename = "onepassword")]
    OnePassword {
        /// `op://vault/item/field`.
        reference: String,
        #[serde(default)]
        account: String,
    },
}

/// Fit to be an argument of a command line: not an option, and only of these signs.
fn plain(text: &str, signs: &str) -> bool {
    !text.starts_with('-')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || signs.contains(c))
}

impl SecretSource {
    /// Whether it can be asked for.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        match self {
            Self::Value => true,
            Self::AwsSecretsManager {
                secret_id,
                region,
                profile,
                ..
            } => {
                !secret_id.is_empty()
                    && plain(secret_id, ":/_+=.@-")
                    && plain(region, "/_+=.@-")
                    && plain(profile, "/_+=.@-")
            }
            Self::OnePassword { reference, account } => {
                let parts = reference.strip_prefix("op://").map(|rest| rest.split('/'));
                parts.is_some_and(|parts| parts.filter(|part| !part.is_empty()).count() >= 3)
                    && reference.len() <= 512
                    && !reference.contains(['\n', '\r', '\0', '`'])
                    && !reference.contains("{{")
                    && !reference.contains("}}")
                    && plain(account, "._:@/-")
            }
        }
    }
}

/// A secret of a project. One without a source is declared and has no value yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSecret {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SecretSource>,
}

/// The programs that hold or fetch the values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretTools {
    pub secret_tool: PathBuf,
    pub op: PathBuf,
    pub aws: PathBuf,
}

impl Default for SecretTools {
    fn default() -> Self {
        Self {
            secret_tool: "secret-tool".into(),
            op: "op".into(),
            aws: "aws".into(),
        }
    }
}

/// Run a program, giving it `input`, and tell what it printed. It is stopped when `time` is over. The error is what
/// it said on its error output.
fn run(mut command: Command, input: Option<&str>, time: Duration) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // A program that does not read it says why when it ends.
        let _ = stdin.write_all(input.as_bytes());
    }
    let read = |mut from: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = from.read_to_string(&mut text);
            text
        })
    };
    let out = child.stdout.take().map(|out| read(Box::new(out)));
    let said = child.stderr.take().map(|err| read(Box::new(err)));
    let until = Instant::now() + time;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(crate::words::said("{}: no answer in time", &[&program]));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let text = |reader: Option<thread::JoinHandle<String>>| {
        reader.and_then(|r| r.join().ok()).unwrap_or_default()
    };
    if status.success() {
        return Ok(text(out));
    }
    let said = text(said);
    let said = said.trim();
    if said.is_empty() {
        Err(String::new())
    } else {
        Err(format!("{program}: {said}"))
    }
}

impl SecretTools {
    /// `secret-tool` with the attributes under which the value of a secret is kept.
    fn keyring(&self, verb: &str, repository: &Path, name: &str) -> Command {
        let mut command = Command::new(&self.secret_tool);
        command.arg(verb);
        if verb == "store" {
            command.arg(format!("--label=orcxide project secret {name}"));
        }
        command
            .args(["application", "orcxide", "project"])
            .arg(repository)
            .args(["name", name]);
        command
    }

    /// What `secret-tool` prints for these arguments, which are not under `application orcxide`. An empty error is
    /// one of which it said nothing.
    pub(crate) fn secret_tool_says<'a>(
        &self,
        arguments: impl Iterator<Item = &'a OsStr>,
        input: Option<&str>,
    ) -> Result<String, String> {
        let mut command = Command::new(&self.secret_tool);
        command.args(arguments);
        run(command, input, KEYRING_TIME)
    }

    /// `secret-tool` with attributes of the caller's own, beside `application orcxide`.
    fn entry(&self, verb: &str, label: Option<&str>, attributes: &[(&str, &OsStr)]) -> Command {
        let mut command = Command::new(&self.secret_tool);
        command.arg(verb);
        if let Some(label) = label {
            command.arg(format!("--label={label}"));
        }
        command.args(["application", "orcxide"]);
        for (attribute, value) in attributes {
            command.arg(attribute).arg(value);
        }
        command
    }

    /// Keep a value that is not of a project under `attributes`.
    ///
    /// # Errors
    ///
    /// When there is no keyring to keep it in; it is then kept nowhere.
    pub fn store_entry(
        &self,
        label: &str,
        attributes: &[(&str, &OsStr)],
        value: &str,
    ) -> Result<(), String> {
        let command = self.entry("store", Some(label), attributes);
        run(command, Some(value), KEYRING_TIME).map(drop)
    }

    /// The value that is kept under `attributes`.
    ///
    /// # Errors
    ///
    /// When the keyring cannot be asked or has nothing under them.
    pub fn lookup_entry(&self, attributes: &[(&str, &OsStr)]) -> Result<String, String> {
        let command = self.entry("lookup", None, attributes);
        match run(command, None, KEYRING_TIME) {
            Ok(value) => Ok(value),
            Err(said) if said.is_empty() => {
                Err(crate::words::said("no value is saved in the keyring", &[]))
            }
            Err(said) => Err(said),
        }
    }

    /// Take what is kept under `attributes` out of the keyring. Nothing there is no problem.
    ///
    /// # Errors
    ///
    /// When the keyring cannot be asked.
    pub fn clear_entry(&self, attributes: &[(&str, &OsStr)]) -> Result<(), String> {
        match run(self.entry("clear", None, attributes), None, KEYRING_TIME) {
            Err(said) if !said.is_empty() => Err(said),
            _ => Ok(()),
        }
    }

    /// Keep a value in the keyring.
    ///
    /// # Errors
    ///
    /// When there is no keyring to keep it in; it is then kept nowhere.
    pub fn store(&self, repository: &Path, name: &str, value: &str) -> Result<(), String> {
        run(
            self.keyring("store", repository, name),
            Some(value),
            KEYRING_TIME,
        )
        .map(drop)
    }

    /// Take a value out of the keyring. One that is not there is no problem.
    ///
    /// # Errors
    ///
    /// When the keyring cannot be asked.
    pub fn clear(&self, repository: &Path, name: &str) -> Result<(), String> {
        match run(self.keyring("clear", repository, name), None, KEYRING_TIME) {
            Err(said) if !said.is_empty() => Err(said),
            _ => Ok(()),
        }
    }

    fn fetch(
        &self,
        repository: &Path,
        name: &str,
        source: &SecretSource,
    ) -> Result<String, String> {
        if !source.is_well_formed() {
            return Err(crate::words::said(
                "the reference of {} is not valid",
                &[name],
            ));
        }
        let fetched = match source {
            SecretSource::Value => {
                run(self.keyring("lookup", repository, name), None, KEYRING_TIME).map_err(|said| {
                    (
                        said,
                        crate::words::said("no value is saved in the keyring", &[]),
                    )
                })
            }
            SecretSource::OnePassword { reference, account } => {
                let mut command = Command::new(&self.op);
                command.args(["--cache=false", "read", "--no-newline", reference]);
                if !account.is_empty() {
                    command.arg(format!("--account={account}"));
                }
                run(command, None, OP_TIME)
                    .map_err(|said| (said, crate::words::said("op read failed", &[])))
            }
            SecretSource::AwsSecretsManager {
                secret_id,
                json_key,
                region,
                profile,
            } => {
                let mut command = Command::new(&self.aws);
                command.args(["secretsmanager", "get-secret-value"]);
                command.arg(format!("--secret-id={secret_id}"));
                command.args(["--query", "SecretString", "--output", "text"]);
                for (option, value) in [("region", region), ("profile", profile)] {
                    if !value.is_empty() {
                        command.arg(format!("--{option}={value}"));
                    }
                }
                return match run(command, None, AWS_TIME) {
                    Ok(text) => of_json(text.strip_suffix('\n').unwrap_or(&text), json_key),
                    Err(said) if said.is_empty() => Err(crate::words::said("aws failed", &[])),
                    Err(said) => Err(said),
                };
            }
        };
        fetched.map_err(
            |(said, otherwise)| {
                if said.is_empty() { otherwise } else { said }
            },
        )
    }
}

/// The value of `key` in a secret of JSON, or all of it when no key is named.
fn of_json(text: &str, key: &str) -> Result<String, String> {
    if key.is_empty() {
        return Ok(text.to_owned());
    }
    let parsed: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| crate::words::said("the secret is not JSON", &[]))?;
    match parsed.get(key) {
        None | Some(serde_json::Value::Null) => {
            Err(crate::words::said("the secret has no key {}", &[key]))
        }
        Some(serde_json::Value::String(value)) => Ok(value.clone()),
        Some(other) => Ok(other.to_string()),
    }
}

/// What other services gave of late, in memory only.
#[derive(Default)]
pub struct SecretCache(Mutex<HashMap<SecretSource, (Instant, String)>>);

impl fmt::Debug for SecretCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the values.
        f.write_str("SecretCache")
    }
}

impl SecretCache {
    fn get(&self, source: &SecretSource) -> Option<String> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = kept
            .get(source)
            .filter(|(when, _)| when.elapsed() < KEPT_FOR);
        let value = found.map(|(_, value)| value.clone());
        drop(kept);
        value
    }

    fn keep(&self, source: SecretSource, value: String) {
        // The keyring answers at once, and its values change under the same source.
        if source != SecretSource::Value {
            let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            kept.insert(source, (Instant::now(), value));
        }
    }
}

/// The variables of those secrets that can be had within the wait of a terminal. The others go on being fetched, and
/// are there for a later terminal.
#[must_use]
pub fn secret_environment(
    tools: &SecretTools,
    cache: &Arc<SecretCache>,
    repository: &Path,
    secrets: &[ProjectSecret],
) -> Vec<(String, String)> {
    let (sender, receiver) = mpsc::channel();
    let mut found = Vec::new();
    let mut awaited = 0;
    for secret in secrets {
        let Some(source) = secret.source.clone() else {
            continue;
        };
        if !secret_name_is_allowed(&secret.name) {
            continue;
        }
        if let Some(value) = cache.get(&source) {
            found.push((secret.name.clone(), value));
            continue;
        }
        let (tools, cache, sender) = (tools.clone(), cache.clone(), sender.clone());
        let (repository, name) = (repository.to_owned(), secret.name.clone());
        awaited += 1;
        thread::spawn(move || {
            if let Ok(value) = tools.fetch(&repository, &name, &source) {
                cache.keep(source, value.clone());
                let _ = sender.send(Some((name, value)));
            } else {
                let _ = sender.send(None);
            }
        });
    }
    let until = Instant::now() + TERMINAL_WAIT;
    for _ in 0..awaited {
        let left = until.saturating_duration_since(Instant::now());
        let Ok(answer) = receiver.recv_timeout(left) else {
            break;
        };
        found.extend(answer);
    }
    // A value with a NUL cannot be a variable.
    found.retain(|(_, value)| !value.contains('\0'));
    found.sort();
    found
}

/// Whether each secret can be had, asked anew; the values are dropped.
#[must_use]
pub fn check_secrets(
    tools: &SecretTools,
    repository: &Path,
    secrets: &[ProjectSecret],
) -> Vec<(String, Result<(), String>)> {
    let check = |secret: &ProjectSecret| {
        let Some(source) = &secret.source else {
            return Err(crate::words::said("no value is set", &[]));
        };
        tools.fetch(repository, &secret.name, source).map(drop)
    };
    secrets
        .iter()
        .map(|secret| (secret.name.clone(), check(secret)))
        .collect()
}
