// The calls of Composio's API, the apps it offers first and how a bot gets its tool follow Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/composio/composio-api.ts
//   src/main/composio/composio-api-answers.ts
//   src/main/composio/composio-bot-tool.ts
//   src/main/composio/composio-key-store.ts
//   src/shared/composio/composio-apps.ts
//   src/shared/composio/composio-curated-apps.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Composio apps as tools of bots, with the owner's own project key. The key stays in the keyring of this computer
//! and is added to each call, so no bot holds it. Each bot is a Composio user of its own, with a session whose MCP
//! server is the bot's tool.

use std::ffi::OsStr;
use std::path::Path;

use orcxide_core::SecretTools;
use serde_json::{Value, json};

use crate::http::{self, Request};

const API: &str = "https://backend.composio.dev";
/// The name of the tool a bot gets.
pub const TOOL: &str = "composio";

/// Whether a tool at `url` is one of Composio's sessions, which is given the key.
pub fn is_session(url: &str) -> bool {
    url.strip_prefix(API)
        .is_some_and(|rest| rest.starts_with("/tool_router/"))
}

/// The apps that are offered before anything is searched for: a slug, a name and one line.
pub const CURATED: [(&str, &str, &str); 12] = [
    ("outlook", "Outlook", "Mail, calendar and contacts"),
    ("microsoft_teams", "Teams", "Chats, channels and meetings"),
    ("notion", "Notion", "Pages, databases and comments"),
    ("jira", "Jira", "Issues, projects and sprints"),
    (
        "hubspot",
        "HubSpot",
        "Contacts, companies, deals and tickets",
    ),
    (
        "salesforce",
        "Salesforce",
        "Accounts, leads and opportunities",
    ),
    ("asana", "Asana", "Tasks, projects and comments"),
    ("airtable", "Airtable", "Bases, tables and records"),
    (
        "zendesk",
        "Zendesk",
        "Tickets, users and help center articles",
    ),
    ("figma", "Figma", "Files, comments and components"),
    ("stripe", "Stripe", "Payments, customers and invoices"),
    ("dropbox", "Dropbox", "Files and folders"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The key is not taken.
    KeyRejected,
    /// What was asked about is not there any more.
    Gone,
    /// The app signs in only through a developer app that the owner adds in Composio.
    NeedsOwnSignIn,
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KeyRejected => write!(out, "Composio no longer accepts the saved key"),
            Self::Gone => write!(out, "Composio no longer has this"),
            Self::NeedsOwnSignIn => write!(out, "this app needs a sign-in set up in Composio"),
            Self::Failed(why) => write!(out, "{why}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolApp {
    pub slug: String,
    pub name: String,
}

/// One of a bot's sign-ins at Composio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub id: String,
    pub app: String,
    /// `ACTIVE` once it can be used.
    pub status: String,
    pub label: Option<String>,
}

impl Connection {
    pub fn is_active(&self) -> bool {
        self.status.eq_ignore_ascii_case("active")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub url: String,
}

/// The Composio user that the bot in `folder` is.
pub fn user_of(folder: &str) -> String {
    format!("orcxide-bot-{folder}")
}

#[derive(Debug, Clone)]
pub struct Api {
    base: String,
    key: String,
}

/// Whether `id` can stand in an address.
fn well_formed(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl Api {
    /// Tests call a stand-in at `base`.
    pub fn at(base: &str, key: &str) -> Self {
        Self {
            base: base.to_owned(),
            key: key.to_owned(),
        }
    }

    fn call(&self, method: &'static str, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        if self.key.is_empty() || self.key.contains(['\r', '\n', '"']) {
            return Err(Error::KeyRejected);
        }
        let request = Request {
            method,
            url: format!("{}/api/v3.1{path}", self.base),
            headers: vec![
                ("x-api-key".to_owned(), self.key.clone()),
                ("Content-Type".to_owned(), "application/json".to_owned()),
            ],
            body: body.map(Value::to_string),
            seconds: Some(15),
            resolve: None,
        };
        let failed = |_: std::io::Error| Error::Failed("Composio didn\u{2019}t answer".to_owned());
        let mut response = http::send(&["curl"], &request).map_err(failed)?;
        let status = response.status;
        let text = response.text(16 * 1024 * 1024).map_err(failed)?;
        let answer: Value = serde_json::from_str(&text).unwrap_or_default();
        let slug = answer["error"]["slug"].as_str();
        match status {
            200..300 => Ok(answer),
            401 => Err(Error::KeyRejected),
            404 => Err(Error::Gone),
            _ if slug == Some("ToolRouterV2_NoManagedAuth") => Err(Error::NeedsOwnSignIn),
            _ => Err(Error::Failed(
                answer["error"]["message"].as_str().map_or_else(
                    || format!("Composio answered {status}"),
                    |message| format!("Composio: {}", message.replace(&self.key, "…")),
                ),
            )),
        }
    }

    /// Apps by use, or those that `search` finds.
    pub fn apps(&self, search: &str) -> Result<Vec<ToolApp>, Error> {
        let mut path = "/toolkits?sort_by=usage&limit=30".to_owned();
        if !search.trim().is_empty() {
            path.push_str("&search=");
            path.push_str(&encoded(search.trim()));
        }
        let page = self.call("GET", &path, None)?;
        Ok(items(&page)
            .filter_map(|item| {
                let slug = item["slug"].as_str()?;
                // Composio's own toolkit is the session itself.
                (slug != "composio").then(|| ToolApp {
                    slug: slug.to_owned(),
                    name: item["name"].as_str().unwrap_or(slug).to_owned(),
                })
            })
            .collect())
    }

    /// Settings of a session: the bot connects apps only through orcxide, so it is handed no sign-in link, and it
    /// runs no code at Composio.
    fn settings() -> Value {
        json!({"manage_connections": {"enable": false}, "workbench": {"enable": false}})
    }

    pub fn create_session(&self, user: &str) -> Result<Session, Error> {
        let mut body = Self::settings();
        body["user_id"] = json!(user);
        let answer = self.call("POST", "/tool_router/session", Some(&body))?;
        match (answer["session_id"].as_str(), answer["mcp"]["url"].as_str()) {
            (Some(id), Some(url)) if well_formed(id) => Ok(Session {
                id: id.to_owned(),
                url: url.to_owned(),
            }),
            _ => Err(Error::Failed(
                "Composio didn\u{2019}t make a session".to_owned(),
            )),
        }
    }

    /// Bring a session made before to these settings; [`Error::Gone`] when Composio no longer has it.
    pub fn refresh_session(&self, id: &str) -> Result<(), Error> {
        let path = format!("/tool_router/session/{}", encoded(id));
        self.call("PATCH", &path, Some(&Self::settings())).map(drop)
    }

    /// A short-lived address of the app's sign-in at Composio.
    pub fn connect_link(&self, session: &str, app: &str) -> Result<String, Error> {
        let path = format!("/tool_router/session/{}/link", encoded(session));
        let answer = self.call("POST", &path, Some(&json!({"toolkit": app})))?;
        answer["redirect_url"]
            .as_str()
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned)
            .ok_or_else(|| Error::Failed("Composio gave no sign-in address".to_owned()))
    }

    /// Every sign-in of `user`.
    pub fn connections(&self, user: &str) -> Result<Vec<Connection>, Error> {
        let mut all = Vec::new();
        let mut cursor = None::<String>;
        // The cap keeps a cursor that runs away from looping.
        for _ in 0..20 {
            let mut path = format!("/connected_accounts?user_ids={}&limit=100", encoded(user));
            if let Some(cursor) = &cursor {
                path.push_str("&cursor=");
                path.push_str(&encoded(cursor));
            }
            let page = self.call("GET", &path, None)?;
            all.extend(items(&page).filter_map(|item| {
                Some(Connection {
                    id: item["id"].as_str()?.to_owned(),
                    app: item["toolkit"]["slug"].as_str()?.to_owned(),
                    status: item["status"].as_str().unwrap_or_default().to_owned(),
                    label: item["state"]["val"]["displayName"]
                        .as_str()
                        .map(str::to_owned),
                })
            }));
            cursor = page["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    pub fn disconnect(&self, account: &str) -> Result<(), Error> {
        let path = format!("/connected_accounts/{}", encoded(account));
        match self.call("DELETE", &path, None) {
            Err(Error::Gone) => Ok(()),
            other => other.map(drop),
        }
    }
}

fn items(page: &Value) -> impl Iterator<Item = &Value> {
    page["items"].as_array().into_iter().flatten()
}

/// The key and the sessions, in the keyring.
#[derive(Debug, Clone, Default)]
pub struct Store(pub SecretTools);

const KEY: [(&str, &str); 1] = [("composio", "key")];

fn session_of(home: &Path) -> [(&'static str, &OsStr); 2] {
    [
        ("composio", OsStr::new("session")),
        ("bot-home", home.as_os_str()),
    ]
}

impl Store {
    pub fn key(&self) -> Option<String> {
        let attributes = KEY.map(|(name, value)| (name, OsStr::new(value)));
        self.0.lookup_entry(&attributes).ok()
    }

    pub fn save_key(&self, key: &str) -> Result<(), String> {
        let attributes = KEY.map(|(name, value)| (name, OsStr::new(value)));
        self.0
            .store_entry("orcxide Composio key", &attributes, key.trim())
    }

    pub fn remove_key(&self) -> Result<(), String> {
        let attributes = KEY.map(|(name, value)| (name, OsStr::new(value)));
        self.0.clear_entry(&attributes)
    }

    /// The session of the bot with this `home`. It is kept here, not only in the bot's tools file: the bot can write
    /// that file, and the key must go nowhere but where this says.
    pub fn session(&self, home: &Path) -> Option<Session> {
        let kept = self.0.lookup_entry(&session_of(home)).ok()?;
        let (id, url) = kept.split_once(' ')?;
        Some(Session {
            id: id.to_owned(),
            url: url.to_owned(),
        })
    }

    pub fn save_session(&self, home: &Path, session: &Session) -> Result<(), String> {
        let kept = format!("{} {}", session.id, session.url);
        self.0
            .store_entry("orcxide Composio session", &session_of(home), &kept)
    }
}

/// Disconnect every app of the bot in `folder` whose home is `home`, and forget its session. A bot that never had
/// one is left alone.
pub fn forget(api_at: &str, store: &Store, home: &Path, folder: &str) -> Result<(), String> {
    if store.session(home).is_none() {
        return Ok(());
    }
    if let Some(key) = store.key() {
        let api = Api::at(api_at, &key);
        let said = |error: Error| error.to_string();
        for connection in api.connections(&user_of(folder)).map_err(said)? {
            api.disconnect(&connection.id).map_err(said)?;
        }
    }
    store.0.clear_entry(&session_of(home))
}

/// Where Composio is called.
pub const fn api() -> &'static str {
    API
}

/// The session of the bot with this `home`, made or made anew when Composio no longer has the one that was kept.
pub fn ensure_session(
    api: &Api,
    store: &Store,
    home: &Path,
    folder: &str,
) -> Result<Session, String> {
    let said = |error: Error| error.to_string();
    if let Some(session) = store.session(home) {
        match api.refresh_session(&session.id) {
            Ok(()) => return Ok(session),
            Err(Error::Gone) => {}
            Err(error) => return Err(said(error)),
        }
    }
    let session = api.create_session(&user_of(folder)).map_err(said)?;
    store.save_session(home, &session)?;
    Ok(session)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::mcp_bridge::tests::stand_in;

    #[test]
    fn a_session_is_made_once_and_the_key_goes_in_its_header() {
        let root = std::env::temp_dir().join(format!("orcxide-composio-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store(crate::bot_tool_oauth::tests::keyring(&root));
        let (at, asked) = stand_in(|request| {
            let body = if request
                .line
                .starts_with("POST /api/v3.1/tool_router/session ")
            {
                r#"{"session_id":"trs_1","mcp":{"url":"https://backend.composio.dev/tool_router/trs_1/mcp"}}"#
            } else {
                "{}"
            };
            ("200 OK".to_owned(), String::new(), body.to_owned())
        });
        let api = Api::at(&at, "ak_stand-in");
        let home = root.join("scout");
        let first = ensure_session(&api, &store, &home, "scout").expect("made");
        assert_eq!(first.id, "trs_1");
        assert_eq!(ensure_session(&api, &store, &home, "scout"), Ok(first));
        let asked = asked.lock().expect("lock");
        assert_eq!(asked.len(), 2, "made once, then brought up to date");
        assert!(asked[1].line.starts_with("PATCH "));
        drop(asked);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sign_ins_are_listed_and_a_refused_key_is_told_apart() {
        let (at, _) = stand_in(|request| {
            if request.line.contains("/connected_accounts?") {
                let body = r#"{"items":[{"id":"ca_1","status":"ACTIVE","toolkit":{"slug":"notion"},
                    "state":{"val":{"displayName":"ann"}}}]}"#;
                ("200 OK".to_owned(), String::new(), body.to_owned())
            } else {
                (
                    "401 Unauthorized".to_owned(),
                    String::new(),
                    "{}".to_owned(),
                )
            }
        });
        let api = Api::at(&at, "ak_stand-in");
        let listed = api.connections("u").expect("listed");
        assert!(listed[0].is_active() && listed[0].app == "notion");
        assert_eq!(listed[0].label.as_deref(), Some("ann"));
        assert_eq!(api.apps(""), Err(Error::KeyRejected));
    }
}
