// Which new mail and coming meetings start a bot's automation follows Orca (https://github.com/stablyai/orca), commit
// 544803b9c:
//   src/shared/automation-google-triggers.ts
//   src/main/google/google-trigger-match.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Gmail and Google Calendar of one bot, signed in to with an OAuth client that its owner made: orcxide has none of its
//! own. Only reading is asked for. The refresh token is in the keyring.

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::Timestamp;
use orcxide_core::SecretTools;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::bot_tool_oauth::{encoded, random, returned};
use crate::github::Event;
use crate::http::{self, Request};

const SCOPES: &str = "https://www.googleapis.com/auth/gmail.readonly \
     https://www.googleapis.com/auth/calendar.readonly";
/// How long the browser is waited for.
const ATTEMPT: Duration = Duration::from_mins(5);
/// The most mail that one look takes.
const MAIL: usize = 25;
/// The most minutes before a meeting that can be asked for.
pub const MOST_MINUTES: u32 = 24 * 60;

/// Where Google is; a test puts itself in its place.
#[derive(Debug, Clone)]
pub struct Ends {
    pub authorization: String,
    pub token: String,
    pub revocation: String,
    pub gmail: String,
    pub calendar: String,
}

impl Default for Ends {
    fn default() -> Self {
        Self {
            authorization: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revocation: "https://oauth2.googleapis.com/revoke".into(),
            gmail: "https://gmail.googleapis.com/gmail/v1/users/me".into(),
            calendar: "https://www.googleapis.com/calendar/v3".into(),
        }
    }
}

/// What a rule listens for.
#[derive(Debug, Default)]
pub struct Mail<'a> {
    /// Sender addresses or domains; only mail whose sender the domain check of Gmail passed.
    pub from: &'a [String],
    /// Addresses it went to.
    pub to: &'a [String],
    pub label: Option<&'a str>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

/// The sign-in of one bot.
pub struct Google {
    home: PathBuf,
    secrets: SecretTools,
    curl: Vec<String>,
    ends: Ends,
}

/// One sign-in that waits for the browser.
pub struct Attempt {
    google: Google,
    client_id: String,
    client_secret: String,
    /// The page to open.
    pub authorization: String,
    listener: TcpListener,
    verifier: String,
    state: String,
    redirect: String,
}

fn form(fields: &[(&str, &str)]) -> String {
    let fields = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", encoded(value)));
    fields.collect::<Vec<_>>().join("&")
}

/// The id and the secret out of the file of an OAuth client of a desktop app, as Google gives it.
fn client(file: &str) -> Result<(String, String), String> {
    let read: Value = serde_json::from_str(file).map_err(|_| "the client file is not JSON")?;
    let part = &read["installed"];
    match (part["client_id"].as_str(), part["client_secret"].as_str()) {
        (Some(id), Some(secret)) => Ok((id.to_owned(), secret.to_owned())),
        _ => Err("this is not the file of an OAuth client of type \"Desktop app\"".to_owned()),
    }
}

impl Google {
    pub const fn new(home: PathBuf, secrets: SecretTools, curl: Vec<String>, ends: Ends) -> Self {
        Self {
            home,
            secrets,
            curl,
            ends,
        }
    }

    pub fn of_user(home: &Path) -> Self {
        let curl = vec!["curl".to_owned()];
        Self::new(
            home.to_path_buf(),
            SecretTools::default(),
            curl,
            Ends::default(),
        )
    }

    fn marker(&self) -> PathBuf {
        self.home.join(".orcxide").join("google")
    }

    /// The address that is signed in, when one is.
    pub fn account(&self) -> Option<String> {
        let text = fs::read_to_string(self.marker()).ok()?;
        Some(text.trim().to_owned())
    }

    fn attributes(&self) -> [(&'static str, &OsStr); 2] {
        [
            ("bot-home", self.home.as_os_str()),
            ("service", OsStr::new("google")),
        ]
    }

    fn send(
        &self,
        method: &'static str,
        url: String,
        token: Option<&str>,
        body: Option<String>,
    ) -> Result<(u16, Value), String> {
        let mut headers = Vec::new();
        if let Some(token) = token {
            headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        if body.is_some() {
            let kind = "application/x-www-form-urlencoded".to_owned();
            headers.push(("Content-Type".to_owned(), kind));
        }
        let request = Request {
            method,
            url,
            headers,
            body,
            seconds: Some(20),
            resolve: None,
        };
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        let mut answer = http::send(&curl, &request).map_err(|error| error.to_string())?;
        let text = answer.text(4 << 20).map_err(|error| error.to_string())?;
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((answer.status, value))
    }

    fn get(&self, url: String, token: &str) -> Result<Value, String> {
        let (status, value) = self.send("GET", url, Some(token), None)?;
        if status == 200 {
            return Ok(value);
        }
        let said = value["error"]["message"].as_str().unwrap_or_default();
        Err(format!("Google answered {status} {said}"))
    }

    /// Start a sign-in with the OAuth client of `file`.
    pub fn begin(self, file: &str) -> Result<Attempt, String> {
        let (client_id, client_secret) = client(file)?;
        let failed = |error: std::io::Error| error.to_string();
        let listener = TcpListener::bind("127.0.0.1:0").map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let (verifier, state) = (random().map_err(failed)?, random().map_err(failed)?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let asked = form(&[
            ("client_id", &client_id),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &state),
            ("access_type", "offline"),
            ("prompt", "consent"),
        ]);
        let authorization = format!("{}?{asked}", self.ends.authorization);
        Ok(Attempt {
            google: self,
            client_id,
            client_secret,
            authorization,
            listener,
            verifier,
            state,
            redirect,
        })
    }

    fn token(&self, fields: &[(&str, &str)]) -> Result<Value, String> {
        let url = self.ends.token.clone();
        let (status, value) = self.send("POST", url, None, Some(form(fields)))?;
        if status == 200 {
            return Ok(value);
        }
        let said = value["error"].as_str().unwrap_or_default();
        Err(format!("Google refused the sign-in: {status} {said}"))
    }

    /// An access token, made from what is kept.
    fn access(&self) -> Result<String, String> {
        let kept = self.secrets.lookup_entry(&self.attributes())?;
        let kept: Kept = serde_json::from_str(&kept).map_err(|error| error.to_string())?;
        let answer = self.token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &kept.refresh_token),
            ("client_id", &kept.client_id),
            ("client_secret", &kept.client_secret),
        ])?;
        let token = answer["access_token"].as_str();
        token
            .map(str::to_owned)
            .ok_or_else(|| "Google gave no token".to_owned())
    }

    /// End the sign-in, here and at Google.
    pub fn disconnect(&self) -> Result<(), String> {
        if self.account().is_none() {
            return Ok(());
        }
        if let Ok(kept) = self.secrets.lookup_entry(&self.attributes())
            && let Ok(kept) = serde_json::from_str::<Kept>(&kept)
        {
            let url = self.ends.revocation.clone();
            let body = form(&[("token", &kept.refresh_token)]);
            // Revoked there when it can be; forgotten here in any case.
            let _ = self.send("POST", url, None, Some(body));
        }
        self.secrets.clear_entry(&self.attributes())?;
        fs::remove_file(self.marker()).map_err(|error| error.to_string())
    }

    /// The mail of the last day that `rule` takes, one event for each.
    pub fn mail(&self, rule: &Mail) -> Result<Vec<Event>, String> {
        let token = self.access()?;
        let mut query = vec!["newer_than:1d".to_owned()];
        let any = |key: &str, list: &[String]| {
            let each: Vec<String> = list.iter().map(|one| format!("{key}:{one}")).collect();
            (!each.is_empty()).then(|| format!("{{{}}}", each.join(" ")))
        };
        query.extend(any("from", rule.from));
        query.extend(any("to", rule.to));
        query.extend(rule.label.map(|label| format!("label:\"{label}\"")));
        let url = format!(
            "{}/messages?maxResults={MAIL}&q={}",
            self.ends.gmail,
            encoded(&query.join(" "))
        );
        let listed = self.get(url, &token)?;
        let mut found = Vec::new();
        for one in listed["messages"].as_array().into_iter().flatten() {
            let Some(id) = one["id"].as_str() else {
                continue;
            };
            let url = format!(
                "{}/messages/{}?format=metadata&metadataHeaders=From&metadataHeaders=To&metadataHeaders=Cc\
                 &metadataHeaders=Subject&metadataHeaders=Authentication-Results",
                self.ends.gmail,
                encoded(id)
            );
            let message = self.get(url, &token)?;
            found.extend(mail_event(&message, rule));
        }
        Ok(found)
    }

    /// The meetings of `calendar` that start within `minutes`, one event for each start.
    pub fn coming(&self, calendar: &str, minutes: u32, now: i64) -> Result<Vec<Event>, String> {
        let token = self.access()?;
        let at = |second: i64| {
            Timestamp::from_second(second)
                .map(|time| time.to_string())
                .map_err(|error| error.to_string())
        };
        let url = format!(
            "{}/calendars/{}/events?singleEvents=true&orderBy=startTime&maxResults=50&timeMin={}&timeMax={}",
            self.ends.calendar,
            encoded(calendar),
            encoded(&at(now)?),
            encoded(&at(now + i64::from(minutes) * 60)?),
        );
        let listed = self.get(url, &token)?;
        let items = listed["items"].as_array().into_iter().flatten();
        Ok(items
            .filter_map(|item| meeting(item, minutes, now))
            .collect())
    }
}

impl Attempt {
    /// Wait for the browser to come back, and keep what it brought. It gives the address that was signed in.
    pub fn wait(self) -> Result<String, String> {
        let failed = |error: std::io::Error| error.to_string();
        self.listener.set_nonblocking(true).map_err(failed)?;
        let until = Instant::now() + ATTEMPT;
        let parameters = loop {
            if Instant::now() > until {
                return Err("the sign-in expired".to_owned());
            }
            let Ok((mut stream, _)) = self.listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            stream.set_nonblocking(false).map_err(failed)?;
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .map_err(failed)?;
            let mut line = String::new();
            let read = BufReader::new(&stream).read_line(&mut line);
            let ours = read
                .ok()
                .and_then(|_| returned(line.trim_end(), &self.state));
            let status = if ours.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nYou can close this tab."
            );
            if let Some(parameters) = ours {
                break parameters;
            }
        };
        let code = parameters.iter().find(|(name, _)| name == "code");
        let code = &code.ok_or("access was not allowed")?.1;
        let google = &self.google;
        let answer = google.token(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
        ])?;
        let (Some(access), Some(refresh)) = (
            answer["access_token"].as_str(),
            answer["refresh_token"].as_str(),
        ) else {
            return Err("Google gave no token to keep".to_owned());
        };
        let profile = google.get(format!("{}/profile", google.ends.gmail), access)?;
        let account = profile["emailAddress"].as_str().unwrap_or("?").to_owned();
        let kept = serde_json::to_string(&Kept {
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            refresh_token: refresh.to_owned(),
        })
        .map_err(|error| error.to_string())?;
        google
            .secrets
            .store_entry("orcxide bot Google sign-in", &google.attributes(), &kept)?;
        let marker = google.marker();
        if let Some(directory) = marker.parent() {
            fs::create_dir_all(directory).map_err(failed)?;
        }
        fs::write(marker, &account).map_err(failed)?;
        Ok(account)
    }
}

/// The address in `From: Dana <dana@example.com>`, in small letters.
fn address(said: &str) -> String {
    let inside = said
        .rsplit_once('<')
        .and_then(|(_, rest)| rest.split_once('>'));
    inside
        .map_or(said, |(address, _)| address)
        .trim()
        .to_ascii_lowercase()
}

/// An entry with `@` is one address; without, a domain and what is under it.
fn matches(address: &str, wanted: &str) -> bool {
    let wanted = wanted.to_ascii_lowercase();
    if wanted.contains('@') {
        return address == wanted;
    }
    let domain = address.rsplit_once('@').map_or("", |(_, domain)| domain);
    domain == wanted || domain.ends_with(&format!(".{wanted}"))
}

/// The values of the headers of a message that are called `wanted`, in the order they are in.
fn values<'a>(headers: &'a [Value], wanted: &'static str) -> impl Iterator<Item = &'a str> {
    let named = headers.iter().filter(move |header| {
        header["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
    });
    named.filter_map(|header| header["value"].as_str())
}

fn mail_event(message: &Value, rule: &Mail) -> Option<Event> {
    let id = message["id"].as_str()?;
    let thread = message["threadId"].as_str()?;
    let headers = message["payload"]["headers"].as_array()?;
    let first = |wanted| values(headers, wanted).next().unwrap_or_default();
    if !rule.from.is_empty() {
        let sender = address(first("From"));
        // A forged sender must never start a run: the first such header is the one that Gmail wrote.
        let checked = first("Authentication-Results");
        let verified = checked.starts_with("mx.google.com") && checked.contains("dmarc=pass");
        if !verified || !rule.from.iter().any(|wanted| matches(&sender, wanted)) {
            return None;
        }
    }
    if !rule.to.is_empty() {
        let went = format!("{},{}", first("To"), first("Cc"));
        let mut to = went.split(',').map(address);
        if !to.any(|one| rule.to.iter().any(|wanted| matches(&one, wanted))) {
            return None;
        }
    }
    Some(Event {
        key: format!("gmail:{id}"),
        url: format!("https://mail.google.com/mail/#all/{thread}"),
        // What `contains=` looks in is the subject.
        text: first("Subject").to_owned(),
        label: None,
        projects: Vec::new(),
    })
}

/// A meeting that starts within `minutes`. One of a whole day has no start to be before.
fn meeting(item: &Value, minutes: u32, now: i64) -> Option<Event> {
    let id = item["id"].as_str()?;
    let start: Timestamp = item["start"]["dateTime"].as_str()?.parse().ok()?;
    let start = start.as_second();
    if item["status"] == "cancelled" || start < now || start - i64::from(minutes) * 60 > now {
        return None;
    }
    Some(Event {
        key: format!("calendar:{id}:{start}:{minutes}"),
        url: item["htmlLink"].as_str().unwrap_or_default().to_owned(),
        text: item["summary"].as_str().unwrap_or_default().to_owned(),
        label: None,
        projects: Vec::new(),
    })
}

#[cfg(test)]
pub mod tests {
    use std::io::Read as _;
    use std::net::TcpStream;
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;
    use crate::mcp_bridge::tests::{Asked, stand_in};

    /// A stand-in of Google, and what it was asked.
    fn google() -> (Ends, Arc<Mutex<Vec<Asked>>>) {
        let (at, asked) = stand_in(|request| {
            let path = request.line.split(' ').nth(1).unwrap_or_default();
            let mail = |from: &str, checked: &str| {
                json!({"id": "m1", "threadId": "t1", "payload": {"headers": [
                    {"name": "From", "value": from},
                    {"name": "To", "value": "me@example.org"},
                    {"name": "Subject", "value": "Invoice"},
                    {"name": "Authentication-Results", "value": checked}]}})
            };
            let body = if path == "/token" {
                json!({"access_token": "a", "refresh_token": "r"})
            } else if path == "/gmail/profile" {
                json!({"emailAddress": "me@example.org"})
            } else if path.starts_with("/gmail/messages?") {
                json!({"messages": [{"id": "m1"}]})
            } else if path.starts_with("/gmail/messages/") {
                mail("Dana <dana@example.com>", "mx.google.com; dmarc=pass")
            } else if path.starts_with("/calendar/") {
                json!({"items": [
                    {"id": "e1", "summary": "Sync", "htmlLink": "https://cal/e1",
                        "start": {"dateTime": "2030-01-01T00:05:00Z"}},
                    {"id": "e2", "start": {"date": "2030-01-01"}},
                    {"id": "e3", "start": {"dateTime": "2029-12-31T23:59:00Z"}}]})
            } else {
                json!({})
            };
            ("200 OK".into(), String::new(), body.to_string())
        });
        let ends = Ends {
            authorization: format!("{at}/authorize"),
            token: format!("{at}/token"),
            revocation: format!("{at}/revoke"),
            gmail: format!("{at}/gmail"),
            calendar: format!("{at}/calendar"),
        };
        (ends, asked)
    }

    #[cfg(unix)]
    #[test]
    fn google_is_signed_in_to_read_and_left() {
        let root = std::env::temp_dir().join(format!("orcxide-google-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let secrets = crate::bot_tool_oauth::tests::keyring(&root);
        let (ends, asked) = google();
        let made = || {
            Google::new(
                root.clone(),
                secrets.clone(),
                vec!["curl".into()],
                ends.clone(),
            )
        };
        assert!(made().begin(r#"{"web":{}}"#).is_err());
        let attempt = made()
            .begin(r#"{"installed":{"client_id":"c","client_secret":"s"}}"#)
            .expect("begun");
        let page = attempt.authorization.clone();
        assert!(page.contains("gmail.readonly") && page.contains("code_challenge_method=S256"));
        let asked_for = |name: &str| {
            let found = page.split(['?', '&']).find_map(|p| p.strip_prefix(name));
            found.expect("part").to_owned()
        };
        let (redirect, state) = (asked_for("redirect_uri="), asked_for("state="));
        let at = redirect.split("%3A").nth(2);
        let at = at.and_then(|rest| rest.split("%2F").next());
        let port: u16 = at.expect("a port").parse().expect("a number");
        let browser = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("listening");
            write!(
                stream,
                "GET /callback?code=x&state={state} HTTP/1.1\r\n\r\n"
            )
            .expect("sent");
            let mut said = String::new();
            let _ = stream.read_to_string(&mut said);
        });
        assert_eq!(attempt.wait().expect("signed in"), "me@example.org");
        browser.join().expect("browser");
        assert_eq!(made().account().as_deref(), Some("me@example.org"));

        let from = ["example.com".to_owned()];
        let rule = Mail {
            from: &from,
            ..Mail::default()
        };
        let mail = made().mail(&rule).expect("mail");
        assert_eq!(mail[0].key, "gmail:m1");
        assert_eq!(mail[0].text, "Invoice");
        let now = "2030-01-01T00:00:00Z".parse::<Timestamp>().expect("time");
        let coming = made()
            .coming("primary", 10, now.as_second())
            .expect("events");
        let keys: Vec<&str> = coming.iter().map(|event| event.url.as_str()).collect();
        assert_eq!(keys, ["https://cal/e1"]);

        made().disconnect().expect("left");
        assert_eq!(made().account(), None);
        assert!(made().mail(&rule).is_err());
        let revoked = |asked: &Asked| asked.line.contains("/revoke");
        assert!(asked.lock().expect("asked").iter().any(revoked));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_sender_that_the_domain_check_did_not_pass_starts_nothing() {
        let message = |from: &str, checked: &str| {
            json!({"id": "m", "threadId": "t", "payload": {"headers": [
                {"name": "From", "value": from},
                {"name": "Authentication-Results", "value": checked},
                {"name": "Authentication-Results", "value": "mx.google.com; dmarc=pass"}]}})
        };
        let from = ["example.com".to_owned()];
        let rule = Mail {
            from: &from,
            ..Mail::default()
        };
        let passed = "mx.google.com; dkim=pass; dmarc=pass";
        assert!(mail_event(&message("a@mail.example.com", passed), &rule).is_some());
        for (sender, checked) in [
            ("a@example.com", "mx.google.com; dmarc=fail"),
            ("a@example.com", "evil.example; dmarc=pass"),
            ("a@notexample.com", passed),
            ("a@example.com <b@evil.com>", passed),
        ] {
            assert!(
                mail_event(&message(sender, checked), &rule).is_none(),
                "{sender} {checked}"
            );
        }
    }
}
