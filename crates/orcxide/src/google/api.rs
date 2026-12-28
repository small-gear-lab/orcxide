// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-api-client.ts
//   src/main/google/google-account-tokens.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The calls of Google's APIs as one account: its token is kept fresh, renewed once when Google refuses one that
//! seemed good, and a refusal becomes one sentence that says what to do.

use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;

use serde_json::Value;

use super::readiness::{self, State};
use super::scopes::Service;
use super::store::{Account, Ended, Tokens};
use super::{Host, form, now};
use crate::http::{self, Request};

/// A token that has less than this left is renewed before it is used, in milliseconds.
const AHEAD: i64 = 5 * 60_000;
const SECONDS: u32 = 20;
/// The most of an answer of JSON.
const JSON_BYTES: u64 = 32 << 20;

const UNREACHABLE: &str = "Couldn't reach Google. Try again in a moment.";
/// After a write, a retry could do it twice.
const CUT_OFF: &str =
    "Google made the change, but its answer was cut off. Check the result before trying again.";

/// What a request carries.
pub enum Body {
    None,
    Json(Value),
    /// Bytes of a type of their own.
    Raw(String, Vec<u8>),
}

/// What Google answered.
struct Answer {
    status: u16,
    bytes: Vec<u8>,
    /// The body came to its end, and was not longer than was taken.
    whole: bool,
    large: bool,
}

fn ended_reason(error: &str) -> Option<&'static str> {
    const GONE: &str =
        "Google no longer accepts this app's client (it was deleted or its secret changed).";
    match error {
        "invalid_grant" => Some("Google access ended (revoked, expired, or the password changed)."),
        "invalid_client" | "unauthorized_client" | "deleted_client" => Some(GONE),
        "admin_policy_enforced" => {
            Some("Your Google Workspace admin's policy blocked orcxide's access.")
        }
        "org_internal" => {
            Some("This account isn't in the organization the Google client is limited to.")
        }
        _ => None,
    }
}

/// A file in a folder of this user that holds `bytes`, which `curl` reads.
fn sent(bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let name = crate::bot_tool_oauth::random().map_err(|error| error.to_string())?;
    let path = dir.join(format!("orcxide-google-{name}"));
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    Ok(path)
}

impl Host {
    fn exchange(
        &self,
        request: &Request,
        body: Option<&[u8]>,
        most: u64,
    ) -> Result<Answer, String> {
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        let file = body.map(sent).transpose()?;
        let answer = file
            .as_ref()
            .map_or_else(
                || http::send(&curl, request),
                |file| http::send_file(&curl, request, file),
            )
            .map_err(|_| UNREACHABLE.to_owned())
            .map(|mut answer| {
                let mut bytes = Vec::new();
                let read = (&mut answer.body)
                    .take(most.saturating_add(1))
                    .read_to_end(&mut bytes);
                let large = bytes.len() as u64 > most;
                let length = answer.header("content-length");
                let length = length.and_then(|length| length.parse::<usize>().ok());
                let whole = read.is_ok() && !large && length.is_none_or(|all| bytes.len() >= all);
                Answer {
                    status: answer.status,
                    bytes,
                    whole,
                    large,
                }
            });
        if let Some(file) = file {
            let _ = fs::remove_file(file);
        }
        answer
    }

    /// A read with a token that was just made: its status and what it said.
    pub(super) fn bearer_get(&self, url: &str, token: &str) -> Result<(u16, Value), String> {
        let request = Request {
            method: "GET",
            url: url.to_owned(),
            headers: vec![("Authorization".to_owned(), format!("Bearer {token}"))],
            seconds: Some(10),
            ..Request::default()
        };
        let answer = self.exchange(&request, None, JSON_BYTES)?;
        let value = serde_json::from_slice(&answer.bytes).unwrap_or(Value::Null);
        Ok((answer.status, value))
    }

    /// A form sent to the token or revocation end: the status and what it said.
    pub(super) fn post_form(
        &self,
        url: &str,
        fields: &[(&str, &str)],
    ) -> Result<(u16, Value), String> {
        let request = Request {
            method: "POST",
            url: url.to_owned(),
            headers: vec![(
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            )],
            body: Some(form(fields)),
            seconds: Some(15),
            ..Request::default()
        };
        let answer = self.exchange(&request, None, JSON_BYTES)?;
        let value = serde_json::from_slice(&answer.bytes).unwrap_or(Value::Null);
        Ok((answer.status, value))
    }

    /// The account with a token that works, renewed when it is near its end or when `force` says it was refused.
    pub fn fresh(&self, email: &str, force: bool) -> Result<(Account, String), String> {
        let gone = || format!("{email} isn't connected on this computer. Connect it in orcxide.");
        let mut account = self.store.account(email)?.ok_or_else(gone)?;
        let mut tokens = self.store.tokens(email)?;
        let reconnect =
            |reason: &str| format!("{reason} Ask your owner to reconnect {email} in orcxide.");
        if let Some(ended) = &account.ended {
            return Err(reconnect(&ended.reason));
        }
        let (Some(refresh), current) = (tokens.refresh_token.clone(), tokens.access_token.clone())
        else {
            return Err(reconnect("Google access ended."));
        };
        let at = now();
        if !force
            && account.expires_at > at + AHEAD
            && let Some(token) = &current
        {
            return Ok((account, token.clone()));
        }
        let still = current.filter(|_| !force && account.expires_at > at);
        let answer = self.post_form(
            &self.ends.token.clone(),
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh),
                ("client_id", &account.client_id),
                ("client_secret", &tokens.client_secret),
            ],
        );
        let unreachable =
            || format!("Couldn't reach Google to renew {email}'s sign-in. Try again in a moment.");
        let Ok((status, value)) = answer else {
            return still.map(|token| (account, token)).ok_or_else(unreachable);
        };
        if let (200, Some(token), Some(seconds)) = (
            status,
            value["access_token"].as_str(),
            value["expires_in"].as_i64(),
        ) {
            account.expires_at = at + seconds * 1000;
            if let Some(scope) = value["scope"].as_str() {
                account.granted = scope.split(' ').map(str::to_owned).collect();
            }
            tokens.access_token = Some(token.to_owned());
            if let Some(next) = value["refresh_token"].as_str() {
                tokens.refresh_token = Some(next.to_owned());
            }
            self.store.replace(&account, &tokens, &refresh)?;
            return Ok((account, token.to_owned()));
        }
        let code = value["error"].as_str().unwrap_or_default();
        if let Some(reason) = ended_reason(code) {
            let described = value["error_description"].as_str();
            account.ended = Some(Ended {
                reason: reason.to_owned(),
                google: Some(described.map_or_else(
                    || code.to_owned(),
                    |described| format!("{described} ({code})"),
                )),
            });
            let none = Tokens {
                client_secret: tokens.client_secret,
                ..Tokens::default()
            };
            self.store.replace(&account, &none, &refresh)?;
            return Err(reconnect(reason));
        }
        still.map(|token| (account, token)).ok_or_else(unreachable)
    }
}

/// The APIs as one account.
pub struct Api<'a> {
    pub host: &'a Host,
    pub email: String,
    project: Option<String>,
}

impl<'a> Api<'a> {
    /// As the account `wanted`, else the default of the computer.
    pub fn new(host: &'a Host, wanted: Option<&str>) -> Result<Self, String> {
        let email = match wanted {
            Some(wanted) => wanted.to_owned(),
            None => host.store.default_account()?.ok_or(
                "No Google account is connected on this computer. Ask your owner to connect one in orcxide.",
            )?,
        };
        let account = host.store.account(&email)?.ok_or_else(|| {
            format!("{email} isn't connected on this computer. `orcxide google status` lists the accounts here.")
        })?;
        Ok(Self {
            host,
            email: account.email,
            project: account.project_id,
        })
    }

    fn call(
        &self,
        method: &'static str,
        url: &str,
        body: &Body,
        extra: &[(String, String)],
        most: u64,
    ) -> Result<Answer, String> {
        let (content, bytes) = match body {
            Body::None => (None, None),
            Body::Json(value) => (
                Some("application/json".to_owned()),
                Some(value.to_string().into_bytes()),
            ),
            Body::Raw(content, bytes) => (Some(content.clone()), Some(bytes.clone())),
        };
        let mut refused = false;
        loop {
            let (_, token) = self.host.fresh(&self.email, refused)?;
            let mut headers = vec![("Authorization".to_owned(), format!("Bearer {token}"))];
            headers.extend_from_slice(extra);
            if let Some(content) = &content {
                headers.push(("Content-Type".to_owned(), content.clone()));
            }
            let request = Request {
                method,
                url: url.to_owned(),
                headers,
                seconds: Some(SECONDS),
                ..Request::default()
            };
            let answer = self.host.exchange(&request, bytes.as_deref(), most)?;
            // A token can be refused before its end. Google acted on nothing it refused, so a write is safe too.
            if answer.status == 401 && !refused {
                refused = true;
                continue;
            }
            return Ok(answer);
        }
    }

    fn failure(&self, service: Service, answer: &Answer) -> String {
        let body = serde_json::from_slice(&answer.bytes).unwrap_or(Value::Null);
        let read = readiness::classify(service, answer.status, &body, self.project.as_deref());
        let detail = read.detail.unwrap_or_default();
        match read.state {
            State::ApiDisabled => format!(
                "{detail} Ask your owner to turn it on: {}",
                read.enable_url.unwrap_or_default()
            ),
            State::NeedsPermission => {
                "Google access for this was not allowed. Ask your owner to reconnect it in orcxide and allow it."
                    .to_owned()
            }
            State::BlockedByAdmin => {
                format!("Your owner's company Google admin blocked this: {detail}")
            }
            _ if answer.status == 401 => {
                "Google refused the sign-in. Ask your owner to reconnect it in orcxide.".to_owned()
            }
            _ if answer.status == 429 => {
                "Google says too many requests right now. Wait a minute and try again.".to_owned()
            }
            _ => format!("Google refused: {detail}"),
        }
    }

    fn json(
        &self,
        service: Service,
        method: &'static str,
        url: &str,
        body: &Body,
        extra: &[(String, String)],
        read_only: bool,
    ) -> Result<Option<Value>, String> {
        let answer = self.call(method, url, body, extra, JSON_BYTES)?;
        if answer.status == 404 && method == "GET" {
            return Ok(None);
        }
        if !(200..300).contains(&answer.status) {
            return Err(self.failure(service, &answer));
        }
        let cut = if read_only { UNREACHABLE } else { CUT_OFF };
        if !answer.whole {
            return Err(cut.to_owned());
        }
        if answer.bytes.is_empty() {
            return Ok(Some(Value::Null));
        }
        serde_json::from_slice(&answer.bytes)
            .map(Some)
            .map_err(|_| "Google answered in a shape orcxide does not understand.".to_owned())
    }

    /// What is at `url`; `None` when Google says that there is no such thing.
    pub fn find(&self, service: Service, url: &str) -> Result<Option<Value>, String> {
        self.find_with(service, url, &[])
    }

    /// [`Self::find`] with headers of its own, as the resource key of a link.
    pub fn find_with(
        &self,
        service: Service,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<Option<Value>, String> {
        self.json(service, "GET", url, &Body::None, headers, true)
    }

    pub fn get(&self, service: Service, url: &str) -> Result<Value, String> {
        self.find(service, url)?
            .ok_or_else(|| "Google found nothing there.".to_owned())
    }

    /// A POST that only reads.
    pub fn lookup(&self, service: Service, url: &str, body: Value) -> Result<Value, String> {
        let found = self.json(service, "POST", url, &Body::Json(body), &[], true)?;
        Ok(found.unwrap_or_default())
    }

    /// A write. With `version`, refused when what is changed has another one by now.
    pub fn send(
        &self,
        service: Service,
        method: &'static str,
        url: &str,
        body: &Body,
        version: Option<&str>,
    ) -> Result<Value, String> {
        let version = version.map(|version| ("If-Match".to_owned(), version.to_owned()));
        let done = self.json(service, method, url, body, version.as_slice(), false)?;
        Ok(done.unwrap_or_default())
    }

    /// The bytes of a file of at most `most`.
    pub fn bytes(&self, service: Service, url: &str, most: u64) -> Result<Vec<u8>, String> {
        self.bytes_with(service, url, most, &[])
    }

    /// [`Self::bytes`] with headers of its own.
    pub fn bytes_with(
        &self,
        service: Service,
        url: &str,
        most: u64,
        headers: &[(String, String)],
    ) -> Result<Vec<u8>, String> {
        let answer = self.call("GET", url, &Body::None, headers, most)?;
        if !(200..300).contains(&answer.status) {
            return Err(self.failure(service, &answer));
        }
        if answer.large {
            return Err(format!(
                "That file is larger than {} MB, more than orcxide hands an agent at once. Open it in Google instead.",
                most >> 20
            ));
        }
        if !answer.whole {
            return Err(UNREACHABLE.to_owned());
        }
        Ok(answer.bytes)
    }
}
