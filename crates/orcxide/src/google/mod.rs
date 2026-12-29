// The Google of this computer follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-connect.ts
//   src/main/bots/connectors/bot-google-access.ts
//   src/shared/google/google-who-can-ask-warning.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Gmail, Calendar, Drive, Docs, Sheets and contacts, as the accounts that are signed in on this computer with the
//! OAuth client of the owner: orcxide has none of its own.

pub mod api;
pub mod calendar;
pub mod client_file;
pub mod contacts;
pub mod docs;
pub mod draft;
pub mod drive;
mod html;
pub mod mail;
mod markdown;
pub mod readiness;
pub mod scopes;
pub mod setup;
pub mod sheets;
pub mod signin;
pub mod store;
pub mod text;
pub mod triggers;
pub mod zone;

#[cfg(test)]
pub mod tests;

use std::path::PathBuf;

use orcxide_core::{Places, SecretTools};

use crate::bot_tool_oauth::encoded;
use store::{Access, Client, Store};

/// Where Google is; a test puts itself in its place. Nothing outside the program can change it, as the tokens go
/// there.
#[derive(Debug, Clone)]
pub struct Ends {
    pub authorization: String,
    pub token: String,
    pub revocation: String,
    pub gmail: String,
    /// Where a mail with its files is sent to.
    pub gmail_upload: String,
    pub calendar: String,
    pub drive: String,
    pub upload: String,
    pub docs: String,
    pub sheets: String,
    pub people: String,
}

impl Default for Ends {
    fn default() -> Self {
        Self {
            authorization: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revocation: "https://oauth2.googleapis.com/revoke".into(),
            gmail: "https://gmail.googleapis.com/gmail/v1/users/me".into(),
            gmail_upload: "https://gmail.googleapis.com/upload/gmail/v1/users/me".into(),
            calendar: "https://www.googleapis.com/calendar/v3".into(),
            drive: "https://www.googleapis.com/drive/v3".into(),
            upload: "https://www.googleapis.com/upload/drive/v3".into(),
            docs: "https://docs.googleapis.com/v1/documents".into(),
            sheets: "https://sheets.googleapis.com/v4/spreadsheets".into(),
            people: "https://people.googleapis.com/v1".into(),
        }
    }
}

/// Now, in milliseconds since 1970.
pub fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// A query or a form, of names and values.
pub fn form(fields: &[(&str, &str)]) -> String {
    let fields = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", encoded(value)));
    fields.collect::<Vec<_>>().join("&")
}

/// What is kept of Google on this computer, and where Google is.
#[derive(Debug, Clone)]
pub struct Host {
    pub store: Store,
    pub curl: Vec<String>,
    pub ends: Ends,
}

/// What a disconnect did.
pub struct Removed {
    pub email: String,
    /// Whether Google took the grant back, when that was asked.
    pub revoked: Option<bool>,
    pub default: Option<String>,
}

impl Host {
    pub const fn new(dir: PathBuf, secrets: SecretTools, curl: Vec<String>, ends: Ends) -> Self {
        Self {
            store: Store::new(dir, secrets),
            curl,
            ends,
        }
    }

    pub fn of_user() -> Result<Self, String> {
        let places = Places::of_user().ok_or("there is no home directory")?;
        let data = places.registry.parent().ok_or("there is no data folder")?;
        Ok(Self::new(
            data.join("google"),
            SecretTools::default(),
            vec!["curl".to_owned()],
            Ends::default(),
        ))
    }

    pub fn import_client(&self, file: &str) -> Result<Client, String> {
        let client = client_file::parse(file, now())?;
        self.store.save_client(&client)?;
        Ok(client)
    }

    /// Take the account `email` off this computer; with `revoke`, cancel its grant at Google first.
    pub fn disconnect(&self, email: &str, revoke: bool) -> Result<Removed, String> {
        let account = self
            .store
            .account(email)?
            .ok_or_else(|| format!("{email} isn't connected on this computer."))?;
        let revoked = revoke.then(|| {
            let tokens = self.store.tokens(email).ok();
            let token = tokens.and_then(|t| t.refresh_token.or(t.access_token));
            // A grant that Google has ended has nothing left to take back.
            let Some(token) = token else {
                return account.ended.is_some();
            };
            let answer = self.post_form(&self.ends.revocation, &[("token", &token)]);
            answer.is_ok_and(|(status, value)| {
                (200..300).contains(&status) || value["error"] == "invalid_token"
            })
        });
        self.store.remove(email)?;
        Ok(Removed {
            email: store::key(email),
            revoked,
            default: self.store.default_account()?,
        })
    }

    /// Ask Google again what each service of the account `email` can do, and keep the answer.
    pub fn recheck(&self, email: &str) -> Result<(), String> {
        let (mut fresh, token) = self.fresh(email, false)?;
        let tokens = self.store.tokens(&fresh.email)?;
        fresh.services = readiness::check(
            self,
            &token,
            &fresh.granted,
            &fresh.choices,
            fresh.project_id.as_deref(),
        );
        fresh.checked_at = Some(now());
        let refresh = tokens.refresh_token.as_ref();
        refresh.map_or(Ok(()), |refresh| {
            self.store.replace(&fresh, &tokens, refresh)
        })
    }

    /// The accounts that the bot in `folder` may use; `None` while Google is off for it.
    pub fn bot_access(&self, folder: &str) -> Result<Option<Access>, String> {
        Ok(self.store.bots()?.remove(folder))
    }
}

impl Host {
    /// The account that the bot in `folder` uses: none while Google is off for it or no account that it may use is
    /// signed in. It reads the files only, not the keyring.
    pub fn used_by(&self, folder: &str) -> Option<String> {
        let access = self.bot_access(folder).ok()??;
        let accounts = self.store.accounts().ok()?;
        let emails = accounts.into_iter().map(|account| account.email);
        emails.into_iter().find(|email| access.may_use(email))
    }
}

/// What a bot reads while Google is off for it.
pub fn off_for(name: &str) -> String {
    format!(
        "Google is off for {name}. Run `orcxide bot connectors --offer google` to ask your owner."
    )
}

/// The refusal of an account outside the list of a bot.
pub fn not_allowed(name: &str, email: &str, access: &Access) -> String {
    match access.accounts.as_deref() {
        Some([_, ..]) => format!(
            "{name} can't use {email}. Its Google accounts: {}. Ask your owner to add it in orcxide.",
            access.accounts.as_deref().unwrap_or_default().join(", ")
        ),
        _ => format!(
            "{name} can't use {email}: no Google accounts are chosen for {name}. Ask your owner to choose one in orcxide."
        ),
    }
}

/// Said when Google is turned on for a bot that others than its owner can ask.
pub fn who_can_ask_warning(name: &str, askers: &[String]) -> Option<String> {
    let (last, before) = askers.split_last()?;
    let who = if before.is_empty() {
        last.clone()
    } else {
        format!("{} and {last}", before.join(", "))
    };
    Some(format!(
        "{who} will be able to have {name} read and send your email, calendar and files."
    ))
}
