// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-sign-in-run.ts
//   src/main/google/google-sign-in-return.ts
//   src/main/google/google-token-endpoint.ts
//   src/main/google/google-client-check.ts
//   src/main/google/google-sign-in-failures.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One sign-in of an account: the page to open, the address that Google sends the browser back to (taken by a server
//! on this computer, or pasted), and the account that is kept of it.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::scopes::{self, Choice};
use super::store::{Account, Client, Tokens};
use super::{Host, form, now, readiness};
use crate::bot_tool_oauth::random;

/// A link that nobody finishes stops being accepted after this.
const TTL: Duration = Duration::from_mins(5);
const PATH: &str = "/google/callback";

const NOT_THIS: &str = "That address isn't from the Google sign-in orcxide just started on this computer. \
     Start again in orcxide.";

pub struct SignIn<'a> {
    host: &'a Host,
    client: Client,
    choices: Vec<Choice>,
    listener: TcpListener,
    redirect: String,
    state: String,
    verifier: String,
    /// The page to open.
    pub page: String,
    /// Set from elsewhere to give the sign-in up.
    pub cancelled: Arc<AtomicBool>,
}

/// The parameters of an address, decoded; `None` when one is there twice.
fn parameters(query: &str) -> Option<Vec<(String, String)>> {
    let decoded = |value: &str| {
        let bytes = value.as_bytes();
        let mut all = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let hex = value.get(at + 1..at + 3);
            match (bytes[at], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
                (b'%', Some(byte)) => {
                    all.push(byte);
                    at += 2;
                }
                (b'+', _) => all.push(b' '),
                (byte, _) => all.push(byte),
            }
            at += 1;
        }
        String::from_utf8_lossy(&all).into_owned()
    };
    let mut all: Vec<(String, String)> = Vec::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let name = decoded(name);
        if all.iter().any(|(one, _)| *one == name) {
            return None;
        }
        all.push((name, decoded(value)));
    }
    Some(all)
}

fn refusal(refused: &str) -> String {
    match refused {
        "access_denied" => "Google sign-in was cancelled, or access was not allowed.".to_owned(),
        "admin_policy_enforced" => {
            "Your company's Google admin blocked this app. Ask them to allow it.".to_owned()
        }
        "org_internal" => {
            "This Google app is limited to its own company. Sign in with an account from that company."
                .to_owned()
        }
        other => format!(
            "Google refused the sign-in ({}).",
            other.chars().take(64).collect::<String>()
        ),
    }
}

/// The page that the browser ends on.
fn answer(stream: &mut TcpStream, status: &str, line: &str) {
    let line = line
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>orcxide</title><body style=\"font:16px sans-serif;margin:3em\"><p>{line}</p>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

impl Host {
    /// Whether Google still knows the client: `false` only when it says that it does not.
    fn knows(&self, client: &Client) -> bool {
        let answer = self.post_form(
            &self.ends.token,
            &[
                ("grant_type", "authorization_code"),
                ("code", "orcxide-key-check"),
                ("redirect_uri", "http://127.0.0.1"),
                ("client_id", &client.id),
                ("client_secret", &client.secret),
            ],
        );
        let gone = |(_, value): (u16, Value)| {
            matches!(
                value["error"].as_str(),
                Some("invalid_client" | "deleted_client" | "disabled_client")
            )
        };
        !answer.is_ok_and(gone)
    }

    /// A saved account signs in again through the client it signed in with, which may not be the one of the computer
    /// now, while Google still knows it; a new account uses the computer's.
    fn client_for(&self, account: Option<&Account>) -> Result<Client, String> {
        let current = self.store.client()?;
        if let Some(saved) = account
            && current.as_ref().is_none_or(|c| c.id != saved.client_id)
            && let Ok(tokens) = self.store.tokens(&saved.email)
        {
            let own = Client {
                id: saved.client_id.clone(),
                secret: tokens.client_secret,
                project_id: saved.project_id.clone(),
                saved_at: 0,
            };
            if current.is_none() || self.knows(&own) {
                return Ok(own);
            }
        }
        current.ok_or_else(|| {
            "Add your team’s Google client first, in orcxide, from its Desktop app client file."
                .to_owned()
        })
    }

    /// Start a sign-in. `account` picks the one on Google's page; it keeps what it was allowed, and `services` adds
    /// to that. Without either, everything is asked for.
    pub fn sign_in(
        &self,
        account: Option<&str>,
        services: Option<&[Choice]>,
    ) -> Result<SignIn<'_>, String> {
        let saved = account
            .map(|email| self.store.account(email))
            .transpose()?
            .flatten();
        let had = saved.as_ref().map_or_default(|saved| saved.choices.clone());
        let wanted = match services {
            Some(services) => services.to_vec(),
            None if had.is_empty() => Choice::ALL.to_vec(),
            None => Vec::new(),
        };
        let choices = scopes::ordered(wanted.into_iter().chain(had));
        let client = self.client_for(saved.as_ref())?;
        let failed = |error: std::io::Error| error.to_string();
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| {
            "orcxide couldn't open a local port for Google to return to.".to_owned()
        })?;
        let port = listener.local_addr().map_err(failed)?.port();
        let redirect = format!("http://127.0.0.1:{port}{PATH}");
        let (verifier, state) = (random().map_err(failed)?, random().map_err(failed)?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let scope = scopes::asked(&choices);
        let mut asked = vec![
            ("client_id", client.id.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("response_type", "code"),
            ("scope", scope.as_str()),
            ("include_granted_scopes", "true"),
            ("state", state.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            ("prompt", "select_account consent"),
        ];
        asked.extend(account.map(|account| ("login_hint", account)));
        let page = format!("{}?{}", self.ends.authorization, form(&asked));
        Ok(SignIn {
            host: self,
            client,
            choices,
            listener,
            redirect,
            state,
            verifier,
            page,
            cancelled: Arc::default(),
        })
    }
}

impl SignIn<'_> {
    /// The code in the query of a return that is this sign-in's: `None` for anything else, which spends nothing.
    fn returned(&self, query: &str) -> Option<Result<String, String>> {
        let all = parameters(query)?;
        let value = |wanted: &str| {
            let found = all.iter().find(|(name, _)| name == wanted);
            found
                .map(|(_, value)| value.as_str())
                .filter(|v| !v.is_empty())
        };
        if value("state") != Some(&self.state) {
            return None;
        }
        match (value("error"), value("code")) {
            (Some(refused), _) => Some(Err(refusal(refused))),
            (None, Some(code)) => Some(Ok(code.to_owned())),
            (None, None) => None,
        }
    }

    /// The same of a whole address that was pasted; nothing fetches it.
    fn pasted(&self, address: &str) -> Result<Result<String, String>, String> {
        let query = address
            .trim()
            .strip_prefix(&self.redirect)
            .and_then(|rest| rest.strip_prefix('?'))
            .filter(|query| !query.contains('#'))
            .ok_or(NOT_THIS)?;
        self.returned(query).ok_or_else(|| NOT_THIS.to_owned())
    }

    /// Wait for the browser to come back to this computer, or for its address in `pasted`, and keep the account.
    /// `refused` is told of each pasted line that is not taken.
    pub fn finish(
        self,
        pasted: &Receiver<String>,
        refused: &mut dyn FnMut(&str),
    ) -> Result<Account, String> {
        let failed = |error: std::io::Error| error.to_string();
        self.listener.set_nonblocking(true).map_err(failed)?;
        let until = Instant::now() + TTL;
        let (code, tab) = loop {
            if self.cancelled.load(Ordering::Relaxed) {
                return Err("The Google sign-in was cancelled.".to_owned());
            }
            if Instant::now() > until {
                return Err("The Google sign-in expired. Start again in orcxide.".to_owned());
            }
            if let Ok(line) = pasted.try_recv()
                && !line.trim().is_empty()
            {
                match self.pasted(&line) {
                    Ok(code) => break (code, None),
                    Err(why) => refused(&why),
                }
            }
            let Ok((mut stream, _)) = self.listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            let read = BufReader::new(&stream).read_line(&mut line);
            let target = line
                .strip_prefix("GET ")
                .and_then(|rest| rest.split(' ').next());
            let ours = read
                .ok()
                .and(target)
                .and_then(|target| target.strip_prefix(PATH)?.strip_prefix('?'))
                .and_then(|query| self.returned(query));
            match ours {
                Some(code) => break (code, Some(stream)),
                None => answer(
                    &mut stream,
                    "404 Not Found",
                    "This sign-in isn’t for this orcxide. Return to orcxide and try again.",
                ),
            }
        };
        let done = code.and_then(|code| self.keep(&code));
        if let Some(mut tab) = tab {
            match &done {
                Ok(_) => answer(
                    &mut tab,
                    "200 OK",
                    "Signed in to Google. You can close this tab and return to orcxide.",
                ),
                Err(why) => answer(
                    &mut tab,
                    "200 OK",
                    &format!("Couldn’t sign in to Google. {why}"),
                ),
            }
        }
        done
    }

    fn keep(&self, code: &str) -> Result<Account, String> {
        let host = self.host;
        let (status, value) = host
            .post_form(
                &host.ends.token,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("code_verifier", &self.verifier),
                    ("redirect_uri", &self.redirect),
                    ("client_id", &self.client.id),
                    ("client_secret", &self.client.secret),
                ],
            )
            .map_err(|_| {
                "orcxide couldn’t reach Google from this computer. Check your VPN, proxy or HTTPS inspection, \
                 then try again."
                    .to_owned()
            })?;
        let (200, Some(access), Some(seconds)) = (
            status,
            value["access_token"].as_str(),
            value["expires_in"].as_i64(),
        ) else {
            return Err(match value["error"].as_str() {
                Some("invalid_client") => {
                    "Google rejected this app’s client secret. Download the client file again and import it in orcxide."
                }
                Some("invalid_grant") => {
                    "Google says this sign-in was already used or has expired. Start again in orcxide."
                }
                _ => "Google didn’t finish the sign-in. Start again in orcxide.",
            }
            .to_owned());
        };
        let (email, sub) = identity(value["id_token"].as_str())
            .ok_or("Google didn’t say which account signed in. Try again.")?;
        let refresh = value["refresh_token"]
            .as_str()
            .ok_or("Google didn’t return a lasting sign-in. Try again.")?;
        let granted: Vec<String> = value["scope"]
            .as_str()
            .map_or_default(|scope| scope.split(' ').map(str::to_owned).collect());
        let before = host.store.account(&email)?;
        let choices = scopes::ordered(
            self.choices
                .iter()
                .copied()
                .chain(before.map_or_default(|before| before.choices))
                .chain(scopes::covered(&granted)),
        );
        let project = self.client.project_id.as_deref();
        let services = readiness::check(host, access, &granted, &choices, project);
        let at = now();
        let account = Account {
            email,
            sub,
            client_id: self.client.id.clone(),
            project_id: self.client.project_id.clone(),
            granted,
            choices,
            ended: None,
            services,
            checked_at: Some(at),
            connected_at: at,
            expires_at: at + seconds * 1000,
        };
        let tokens = Tokens {
            client_secret: self.client.secret.clone(),
            refresh_token: Some(refresh.to_owned()),
            access_token: Some(access.to_owned()),
        };
        // What was the default stays it, also when this account is one of before.
        host.store.default_account()?;
        host.store.save(&account, &tokens).map_err(|why| {
            format!("orcxide couldn’t save the Google account on this computer. Try again. ({why})")
        })?;
        host.store.default_account()?;
        Ok(account)
    }
}

/// The address and the stable id in the id token that the token end just gave over TLS, which `OpenID` Connect lets a
/// client trust without checking its signature.
fn identity(token: Option<&str>) -> Option<(String, String)> {
    let payload = token?.split('.').nth(1)?;
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    let email = claims["email"]
        .as_str()
        .filter(|email| email.contains('@'))?;
    let sub = claims["sub"].as_str()?;
    (claims["email_verified"] != false).then(|| (email.to_lowercase(), sub.to_owned()))
}
