use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

use super::api::Api;
use super::scopes::{Choice, Service};
use super::store::{Account, Tokens};
use super::{Ends, Host, now};
use crate::mcp_bridge::tests::{Asked, stand_in};

/// A folder of a test, emptied.
pub fn root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("orcxide-google-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("directory");
    root
}

/// What the stand-in of Google answers: the status line and the body.
pub type Answer = (&'static str, Value);

/// A computer whose Google is a stand-in on it, which answers each request by its method, path and body. No request
/// of a test leaves the computer.
pub fn host(
    name: &str,
    answer: impl Fn(&str, &str, &Asked) -> Answer + Send + 'static,
) -> (Host, Arc<Mutex<Vec<Asked>>>) {
    let root = root(name);
    let secrets = crate::bot_tool_oauth::tests::keyring(&root);
    let (at, asked) = stand_in(move |request| {
        let mut parts = request.line.split(' ');
        let (method, path) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        let (status, body) = answer(method, path, request);
        let body = match body {
            Value::String(text) => text,
            Value::Null => String::new(),
            other => other.to_string(),
        };
        (status.to_owned(), String::new(), body)
    });
    let ends = Ends {
        authorization: format!("{at}/authorize"),
        token: format!("{at}/token"),
        revocation: format!("{at}/revoke"),
        gmail: format!("{at}/gmail"),
        gmail_upload: format!("{at}/gmail-upload"),
        calendar: format!("{at}/calendar"),
        drive: format!("{at}/drive"),
        upload: format!("{at}/upload"),
        docs: format!("{at}/docs"),
        sheets: format!("{at}/sheets"),
        people: format!("{at}/people"),
    };
    let host = Host::new(root.join("google"), secrets, vec!["curl".into()], ends);
    (host, asked)
}

/// Keep an account as if it had signed in, with everything allowed and a token that works.
pub fn signed_in(host: &Host, email: &str, connected_at: i64) {
    let choices = Choice::ALL.to_vec();
    let granted = super::scopes::asked(&choices)
        .split(' ')
        .map(str::to_owned)
        .collect();
    let account = Account {
        email: email.to_owned(),
        sub: "1".to_owned(),
        client_id: "c.apps.googleusercontent.com".to_owned(),
        project_id: None,
        granted,
        choices,
        ended: None,
        services: Vec::new(),
        checked_at: None,
        connected_at,
        expires_at: now() + 3_600_000,
    };
    let tokens = Tokens {
        client_secret: "client-secret".to_owned(),
        refresh_token: Some("refresh-1".to_owned()),
        access_token: Some("access-1".to_owned()),
    };
    host.store.save(&account, &tokens).expect("saved");
}

pub fn lines(asked: &Arc<Mutex<Vec<Asked>>>) -> Vec<String> {
    let asked = asked.lock().expect("asked");
    asked.iter().map(|one| one.line.trim().to_owned()).collect()
}

const CLIENT: &str =
    r#"{"installed":{"client_id":"c.apps.googleusercontent.com","client_secret":"client-secret"}}"#;

pub fn signing_in(method: &str, path: &str, request: &Asked) -> Answer {
    let claims = json!({"sub": "7", "email": "Me@Example.org", "email_verified": true});
    let id = format!("x.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let all = super::scopes::asked(&Choice::ALL);
    match (method, path) {
        ("POST", "/token") if request.body.contains("code=good") => (
            "200 OK",
            json!({"access_token": "access-1", "refresh_token": "refresh-1", "expires_in": 3600,
                "scope": all, "id_token": id}),
        ),
        ("POST", "/token") => ("400 Bad Request", json!({"error": "invalid_grant"})),
        ("POST", "/revoke") => ("200 OK", json!({})),
        _ if path.starts_with("/drive/") => (
            "403 Forbidden",
            json!({"error": {"message": "off", "errors": [{"reason": "accessNotConfigured"}]}}),
        ),
        _ => ("200 OK", json!({})),
    }
}

/// Ask the server of a sign-in for `target` as a browser does.
pub fn visit(port: u16, target: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("listening");
    write!(stream, "GET {target} HTTP/1.1\r\n\r\n").expect("sent");
    let mut said = String::new();
    let _ = stream.read_to_string(&mut said);
    said
}

pub fn part(page: &str, name: &str) -> String {
    let found = page.split(['?', '&']).find_map(|p| p.strip_prefix(name));
    found.expect("part").replace("%3A", ":").replace("%2F", "/")
}

#[test]
fn a_sign_in_keeps_the_account_with_its_secrets_in_the_keyring_only() {
    let (host, asked) = host("signin", signing_in);
    assert!(
        host.sign_in(None, None)
            .is_err_and(|why| why.contains("Google client first"))
    );
    host.import_client(CLIENT).expect("imported");
    let signing = host.sign_in(None, None).expect("begun");
    let page = signing.page.clone();
    assert!(page.contains("code_challenge_method=S256") && page.contains("access_type=offline"));
    let (redirect, state) = (part(&page, "redirect_uri="), part(&page, "state="));
    let port: u16 = redirect
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.split_once('/'))
        .expect("a loopback address")
        .0
        .parse()
        .expect("a port");
    let browser = std::thread::spawn(move || {
        // Another's return spends nothing.
        let stray = visit(port, "/google/callback?code=good&state=other");
        let ours = visit(port, &format!("/google/callback?code=good&state={state}"));
        (stray, ours)
    });
    let (_send, pasted) = std::sync::mpsc::channel();
    let account = signing.finish(&pasted, &mut |_| {}).expect("signed in");
    let (stray, ours) = browser.join().expect("browser");
    assert!(stray.starts_with("HTTP/1.1 404"), "{stray}");
    assert!(ours.contains("Signed in to Google"), "{ours}");
    assert_eq!(account.email, "me@example.org");
    let drive = account
        .services
        .iter()
        .find(|s| s.service == Service::Drive);
    assert_eq!(
        drive.map(|s| s.state),
        Some(super::readiness::State::ApiDisabled)
    );
    assert_eq!(
        host.store.default_account(),
        Ok(Some("me@example.org".to_owned()))
    );

    // What is written to files holds no secret.
    let dir = std::env::temp_dir()
        .join(format!("orcxide-google-signin-{}", std::process::id()))
        .join("google");
    for entry in fs::read_dir(dir).expect("folder") {
        let text = fs::read_to_string(entry.expect("entry").path()).expect("text");
        for secret in ["client-secret", "access-1", "refresh-1"] {
            assert!(!text.contains(secret), "{text}");
        }
    }

    let removed = host.disconnect("ME@example.org", true).expect("left");
    assert_eq!((removed.revoked, removed.default), (Some(true), None));
    assert!(
        lines(&asked)
            .iter()
            .any(|line| line.starts_with("POST /revoke"))
    );
    assert!(host.store.tokens("me@example.org").is_err());
}

#[test]
fn a_pasted_address_is_taken_only_when_it_is_of_this_sign_in() {
    let (host, asked) = host("paste", signing_in);
    host.import_client(CLIENT).expect("imported");
    let signing = host.sign_in(None, Some(&[Choice::Gmail])).expect("begun");
    let page = signing.page.clone();
    assert!(!page.contains("auth%2Fdrive"), "{page}");
    let (redirect, state) = (part(&page, "redirect_uri="), part(&page, "state="));
    let (send, pasted) = std::sync::mpsc::channel();
    for line in [
        format!("http://evil.example/google/callback?code=good&state={state}"),
        format!("{redirect}?code=good&state=other"),
        format!("{redirect}?code=good&state={state}&state={state}"),
        format!("{redirect}?code=good&state={state}"),
    ] {
        send.send(line).expect("sent");
    }
    let mut refused = 0;
    signing
        .finish(&pasted, &mut |_| refused += 1)
        .expect("signed in");
    assert_eq!(refused, 3);
    let exchanges = lines(&asked)
        .iter()
        .filter(|l| l.starts_with("POST /token"))
        .count();
    assert_eq!(exchanges, 1);
}

#[test]
fn a_token_that_is_refused_is_renewed_once_and_an_ended_grant_asks_to_reconnect() {
    let (host, asked) = host("renew", |_, path, request| match path {
        "/token" if request.body.contains("refresh_token=refresh-1") => (
            "200 OK",
            json!({"access_token": "access-2", "expires_in": 3600}),
        ),
        "/token" => ("400 Bad Request", json!({"error": "invalid_grant"})),
        _ if request.headers.contains("bearer access-1") => ("401 Unauthorized", json!({})),
        _ => ("200 OK", json!({"ok": true})),
    });
    signed_in(&host, "me@example.org", 1);
    let api = Api::new(&host, None).expect("an account");
    let url = format!("{}/x", host.ends.gmail);
    assert_eq!(api.get(Service::Gmail, &url), Ok(json!({"ok": true})));
    assert_eq!(lines(&asked).len(), 3);

    let mut tokens = host.store.tokens("me@example.org").expect("tokens");
    assert_eq!(tokens.access_token.as_deref(), Some("access-2"));
    tokens.refresh_token = Some("ended".to_owned());
    let account = host
        .store
        .account("me@example.org")
        .expect("read")
        .expect("there");
    host.store.save(&account, &tokens).expect("saved");
    let refused = host.fresh("me@example.org", true).expect_err("ended");
    assert!(
        refused.contains("Ask your owner to reconnect me@example.org"),
        "{refused}"
    );
    let account = host
        .store
        .account("me@example.org")
        .expect("read")
        .expect("there");
    assert!(account.ended.is_some());
    assert_eq!(
        host.store
            .tokens("me@example.org")
            .expect("tokens")
            .refresh_token,
        None
    );
}

#[test]
fn the_oldest_account_is_the_default_until_another_is_picked() {
    let (host, _) = host("default", |_, _, _| ("200 OK", json!({})));
    signed_in(&host, "old@example.org", 1);
    signed_in(&host, "new@example.org", 2);
    let default = |host: &Host| host.store.default_account().expect("read");
    assert_eq!(default(&host).as_deref(), Some("old@example.org"));
    host.store.set_default("NEW@example.org").expect("picked");
    assert_eq!(default(&host).as_deref(), Some("new@example.org"));
    assert!(host.store.set_default("other@example.org").is_err());
    host.disconnect("new@example.org", false).expect("left");
    assert_eq!(default(&host).as_deref(), Some("old@example.org"));
}
