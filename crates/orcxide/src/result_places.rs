//! Where the result of a run goes outside this computer: to the owner or a channel by an incoming webhook, or to an
//! issue of Linear as a comment. Orca posts through its own apps of Slack and others, which orcxide has none of: the
//! owner gives the address of a webhook (of Slack, Discord, Mattermost or whatever takes such a call), and it is kept
//! in the keyring, one entry for a bot and a name.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use orcxide_core::{SecretTools, redact_secrets};
use serde_json::{Value, json};

use crate::github::forges::Env;
use crate::github::trackers::{self, Tracker};
use crate::http::{self, Request};
use crate::i18n::{tr, trf};

/// The name of the channel that is the owner.
pub const OWNER: &str = "owner";

/// Discord takes no longer a message.
const CONTENT: usize = 2000;
const TEXT: usize = 30_000;

/// The channels of one bot. Only their names are in its home.
pub struct Channels {
    home: PathBuf,
    secrets: SecretTools,
    curl: Vec<String>,
}

impl Channels {
    pub const fn new(home: PathBuf, secrets: SecretTools, curl: Vec<String>) -> Self {
        Self {
            home,
            secrets,
            curl,
        }
    }

    pub fn of_user(home: &Path) -> Self {
        Self::new(
            home.to_path_buf(),
            SecretTools::default(),
            vec!["curl".into()],
        )
    }

    fn file(&self) -> PathBuf {
        self.home.join(".orcxide").join("channels.json")
    }

    fn attributes<'a>(&'a self, name: &'a str) -> [(&'static str, &'a OsStr); 2] {
        [
            ("bot-home", self.home.as_os_str()),
            ("channel", OsStr::new(name)),
        ]
    }

    pub fn names(&self) -> Vec<String> {
        let read = fs::read(self.file()).ok();
        read.and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    fn keep(&self, names: &[String]) -> io::Result<()> {
        let file = self.file();
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(file, json!(names).to_string())
    }

    /// Keep the address of `name`, in place of one it had.
    pub fn add(&self, name: &str, url: &str) -> Result<(), String> {
        let plain = !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !plain {
            return Err(tr("The name of a channel is letters, digits, - and _.").to_owned());
        }
        let url = url.trim();
        let here = url.starts_with("http://127.0.0.1:");
        if !(url.starts_with("https://") || here) || url.contains(char::is_whitespace) {
            return Err(tr("The address of a channel starts with https://").to_owned());
        }
        self.secrets
            .store_entry("orcxide bot channel", &self.attributes(name), url)?;
        let mut names = self.names();
        if !names.iter().any(|one| one == name) {
            names.push(name.to_owned());
        }
        self.keep(&names).map_err(|error| error.to_string())
    }

    pub fn remove(&self, name: &str) -> Result<(), String> {
        let mut names = self.names();
        if !names.iter().any(|one| one == name) {
            return Err(trf("There is no channel named {}.", &[name]));
        }
        self.secrets.clear_entry(&self.attributes(name))?;
        names.retain(|one| one != name);
        self.keep(&names).map_err(|error| error.to_string())
    }

    /// Forget every address, of a bot that is deleted.
    pub fn forget(&self) {
        for name in self.names() {
            let _ = self.secrets.clear_entry(&self.attributes(&name));
        }
        let _ = fs::remove_file(self.file());
    }

    /// Say `text` in the channel `name`. What looks like a secret is taken out.
    pub fn post(&self, name: &str, text: &str) -> Result<(), String> {
        let url = self.secrets.lookup_entry(&self.attributes(name))?;
        let text = redact_secrets(text);
        let cut = |most: usize| text.chars().take(most).collect::<String>();
        // Slack and Mattermost read `text`, Discord `content`; each leaves what it does not know.
        let body = json!({"text": cut(TEXT), "content": cut(CONTENT)}).to_string();
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        let request = Request {
            method: "POST",
            url,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some(body),
            seconds: Some(20),
            resolve: None,
        };
        let answer = http::send(&curl, &request).map_err(|error| error.to_string())?;
        let status = answer.status;
        (200..300)
            .contains(&status)
            .then_some(())
            .ok_or_else(|| trf("The channel answered {}.", &[&status.to_string()]))
    }
}

/// Write `text` as a comment on the Linear issue `key`.
pub fn comment(env: Env, key: &str, text: &str) -> Result<(), String> {
    let service = trackers::configured(Tracker::Linear, env)?;
    let found = trackers::graphql(
        &service,
        "query($id: String!) { issue(id: $id) { id } }",
        &json!({ "id": key }),
    )?;
    let Some(id) = found["issue"]["id"].as_str() else {
        return Err(trf("There is no Linear issue {}.", &[key]));
    };
    let written = trackers::graphql(
        &service,
        "mutation($id: String!, $body: String!) { commentCreate(input: {issueId: $id, body: $body}) { success } }",
        &json!({"id": id, "body": redact_secrets(text)}),
    )?;
    (written["commentCreate"]["success"] == Value::Bool(true))
        .then_some(())
        .ok_or_else(|| tr("Linear did not take the comment.").to_owned())
}
