// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-client-file.ts
//   src/shared/google/google-client-config.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Google's own file of an OAuth client: what is downloaded for a "Desktop app" client, and what
//! `google client export` writes for a teammate.

use serde_json::{Value, json};

use super::store::Client;

const MAX_BYTES: usize = 64 * 1024;
const STEPS: &str = "In Google Cloud Console, open Credentials (https://console.cloud.google.com/apis/credentials), \
     choose Create credentials › OAuth client ID › Desktop app, then click Download JSON in the \"OAuth client \
     created\" dialog.";

fn refused(what: &str) -> String {
    format!("{what} {STEPS}")
}

/// The id, the secret and the project of the client in `text`; what it is instead, when it is of the wrong kind.
pub fn parse(text: &str, now: i64) -> Result<Client, String> {
    if text.len() > MAX_BYTES {
        return Err(refused(
            "This file is too large to be a Google client file.",
        ));
    }
    let read: Value = serde_json::from_str(text)
        .map_err(|_| refused("This isn't a Google client file (it isn't JSON)."))?;
    let Some(object) = read.as_object() else {
        return Err(refused("This isn't a Google client file."));
    };
    let kind = object.get("type").and_then(Value::as_str);
    let has = |name| object.contains_key(name);
    if kind == Some("service_account") {
        return Err(refused(
            "This is a service-account key, which can't sign a person in. Choose a Desktop app client instead.",
        ));
    }
    if kind == Some("authorized_user") || has("refresh_token") || has("access_token") {
        return Err(refused(
            "This is a saved Google sign-in, not a client file. Don't share it; orcxide signs you in itself.",
        ));
    }
    if has("web") {
        return Err(refused(
            "This is a Web app client. Choose a Desktop app client.",
        ));
    }
    let Some(installed) = object.get("installed") else {
        return Err(refused("This isn't a Google OAuth client file."));
    };
    let field = |name: &str| {
        let value = installed[name].as_str().map(str::trim);
        value.filter(|value| !value.is_empty() && value.len() <= 512)
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    let id = field("client_id").filter(|id| {
        id.strip_suffix(".apps.googleusercontent.com")
            .is_some_and(|own| !own.is_empty() && own.chars().all(plain))
    });
    match (id, field("client_secret")) {
        (Some(id), Some(secret)) => Ok(Client {
            id: id.to_owned(),
            secret: secret.to_owned(),
            project_id: field("project_id").map(str::to_owned),
            saved_at: now,
        }),
        (_, None)
            if installed.is_object()
                && installed["client_secret"]
                    .as_str()
                    .is_none_or(|s| s.trim().is_empty()) =>
        {
            Err(refused(
                "This Desktop app client file has no client secret. Google includes it only in the file you \
                 download right after creating a client.",
            ))
        }
        _ => Err(refused("This Desktop app client file is damaged.")),
    }
}

/// The client as Google's own file, for a teammate to import.
pub fn write(client: &Client) -> String {
    let mut installed = json!({
        "client_id": client.id,
        "auth_uri": "https://accounts.google.com/o/oauth2/auth",
        "token_uri": "https://oauth2.googleapis.com/token",
        "client_secret": client.secret,
        "redirect_uris": ["http://localhost"],
    });
    if let Some(project) = &client.project_id {
        installed["project_id"] = json!(project);
    }
    format!("{:#}\n", json!({ "installed": installed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_file_of_a_desktop_app_client_is_taken_and_it_is_written_back() {
        let file = r#"{"installed":{"client_id":"1-a.apps.googleusercontent.com","client_secret":"s","project_id":"p"}}"#;
        let client = parse(file, 7).expect("a client");
        assert_eq!((client.secret.as_str(), client.saved_at), ("s", 7));
        assert_eq!(parse(&write(&client), 7), Ok(client));
        for (file, said) in [
            ("x", "isn't JSON"),
            ("[]", "isn't a Google client file."),
            (r#"{"type":"service_account"}"#, "service-account"),
            (r#"{"refresh_token":"r"}"#, "saved Google sign-in"),
            (r#"{"web":{}}"#, "Web app client"),
            (r#"{"other":1}"#, "isn't a Google OAuth client file"),
            (
                r#"{"installed":{"client_id":"1.apps.googleusercontent.com"}}"#,
                "no client secret",
            ),
            (
                r#"{"installed":{"client_id":"evil","client_secret":"s"}}"#,
                "damaged",
            ),
        ] {
            let refused = parse(file, 0).expect_err("refused");
            assert!(refused.contains(said), "{file}: {refused}");
        }
    }
}
