// The calls of the Telegram Bot API and what is read of an update follow Orca (https://github.com/stablyai/orca),
// commit 219953a35e:
//   src/main/telegram/telegram-bot-api.ts
//   src/main/telegram/telegram-api-types.ts
//   src/main/telegram/telegram-addressing.ts
//   src/main/telegram/telegram-router.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Telegram Bot API, called from this computer with the token of the owner's bot. Updates are asked for by long
//! polling, so nothing has to reach this computer. The token is part of the address, which `curl` reads from its
//! input.

use std::io;

use serde_json::{Value, json};

use super::{Incoming, Person, Target};
use crate::http::{self, Request};

/// The most characters of one message.
pub const MOST: usize = 4096;
/// How long Telegram holds a request for updates open, in seconds.
pub const POLL: u32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The token is not taken.
    Rejected,
    /// Another program asks for the updates of this bot, or a webhook gets them.
    Conflict,
    /// Not now; wait this many seconds.
    Later(u64),
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => write!(out, "Telegram rejected the token"),
            Self::Conflict => write!(out, "another program is polling this bot"),
            Self::Later(seconds) => write!(out, "Telegram asks to wait {seconds} seconds"),
            Self::Failed(why) => write!(out, "{why}"),
        }
    }
}

/// The bot of a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Me {
    pub id: String,
    pub username: String,
}

#[derive(Debug, Clone)]
pub struct Api {
    base: String,
    token: String,
    curl: Vec<String>,
}

/// Whether `token` is written as `@BotFather` writes them, which keeps it from changing the address it is put in.
pub fn token_is_well_formed(token: &str) -> bool {
    token.split_once(':').is_some_and(|(id, secret)| {
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && secret.len() >= 8
            && secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

impl Api {
    pub fn new(token: &str) -> Self {
        Self::at("https://api.telegram.org", token)
    }

    /// Tests call a stand-in at `base`.
    pub fn at(base: &str, token: &str) -> Self {
        Self {
            base: base.to_owned(),
            token: token.to_owned(),
            curl: vec!["curl".to_owned()],
        }
    }

    fn call(&self, method: &str, body: &Value, seconds: u32) -> Result<Value, Error> {
        if !token_is_well_formed(&self.token) {
            return Err(Error::Rejected);
        }
        let request = Request {
            method: "POST",
            url: format!("{}/bot{}/{method}", self.base, self.token),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: Some(body.to_string()),
            seconds: Some(seconds),
            resolve: None,
        };
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        // What `curl` says may hold the address, and so the token: only that it failed is told.
        let failed =
            |_: io::Error| Error::Failed(format!("{method}: Telegram could not be reached"));
        let mut response = http::send(&curl, &request).map_err(failed)?;
        let status = response.status;
        let text = response.text(16 * 1024 * 1024).map_err(failed)?;
        let answer: Value = serde_json::from_str(&text).unwrap_or_default();
        if answer["ok"] == json!(true) {
            return Ok(answer["result"].clone());
        }
        Err(match status {
            401 | 404 => Error::Rejected,
            409 => Error::Conflict,
            429 => Error::Later(answer["parameters"]["retry_after"].as_u64().unwrap_or(5)),
            _ => Error::Failed(format!(
                "{method}: {}",
                answer["description"]
                    .as_str()
                    .unwrap_or("no answer")
                    .replace(&self.token, "…")
            )),
        })
    }

    pub fn me(&self) -> Result<Me, Error> {
        let me = self.call("getMe", &json!({}), 30)?;
        match (me["id"].as_i64(), me["username"].as_str()) {
            (Some(id), Some(username)) => Ok(Me {
                id: id.to_string(),
                username: username.to_owned(),
            }),
            _ => Err(Error::Rejected),
        }
    }

    /// Where Telegram delivers the updates of this bot by itself, when somewhere.
    pub fn webhook(&self) -> Result<Option<String>, Error> {
        let info = self.call("getWebhookInfo", &json!({}), 30)?;
        Ok(info["url"]
            .as_str()
            .filter(|url| !url.is_empty())
            .map(str::to_owned))
    }

    pub fn delete_webhook(&self) -> Result<(), Error> {
        self.call("deleteWebhook", &json!({}), 30).map(drop)
    }

    /// The updates from `offset` on, waiting up to `timeout` seconds for one.
    pub fn updates(&self, offset: i64, timeout: u32) -> Result<Vec<Value>, Error> {
        let mut body = json!({"timeout": timeout, "allowed_updates": ["message"]});
        if offset > 0 {
            body["offset"] = json!(offset);
        }
        let result = self.call("getUpdates", &body, timeout + 15)?;
        Ok(result.as_array().cloned().unwrap_or_default())
    }

    pub fn send(&self, target: &Target, text: &str) -> Result<(), Error> {
        let mut body = json!({"chat_id": chat_id(&target.chat), "text": text});
        if let Some(thread) = target.thread {
            body["message_thread_id"] = json!(thread);
        }
        if let Some(reply) = target.reply.as_ref().and_then(|r| r.parse::<i64>().ok()) {
            body["reply_parameters"] =
                json!({"message_id": reply, "allow_sending_without_reply": true});
        }
        self.call("sendMessage", &body, 60).map(drop)
    }

    /// Show that the bot is typing, which lasts some seconds.
    pub fn typing(&self, target: &Target) -> Result<(), Error> {
        let mut body = json!({"chat_id": chat_id(&target.chat), "action": "typing"});
        if let Some(thread) = target.thread {
            body["message_thread_id"] = json!(thread);
        }
        self.call("sendChatAction", &body, 10).map(drop)
    }
}

fn chat_id(chat: &str) -> Value {
    chat.parse::<i64>()
        .map_or_else(|_| json!(chat), |id| json!(id))
}

fn person(from: &Value) -> Person {
    let text = |key: &str| from[key].as_str().unwrap_or_default();
    let username = from["username"].as_str().map(str::to_owned);
    let full = format!("{} {}", text("first_name"), text("last_name"))
        .trim()
        .to_owned();
    let name = if full.is_empty() {
        username
            .as_ref()
            .map_or_else(|| "Someone".to_owned(), |u| format!("@{u}"))
    } else {
        full
    };
    Person {
        id: from["id"]
            .as_i64()
            .map_or_else(String::new, |id| id.to_string()),
        name,
        username,
    }
}

/// The message of `update` to the bot `account`, when it is one that orcxide reads.
pub fn incoming(account: &str, update: &Value) -> Option<Incoming> {
    let message = update.get("message")?;
    let from = message.get("from")?;
    let chat = &message["chat"];
    // Groups come later.
    if chat["type"] != json!("private") {
        return None;
    }
    let chat = chat["id"].as_i64()?;
    let thread = (message["is_topic_message"] == json!(true))
        .then(|| message["message_thread_id"].as_i64())
        .flatten()
        .filter(|&thread| thread != 1);
    let text = message["text"]
        .as_str()
        .or_else(|| message["caption"].as_str());
    let text = text.unwrap_or_default().trim().to_owned();
    if text.is_empty() {
        return None;
    }
    let conversation = thread.map_or_else(
        || format!("telegram:{account}:{chat}:dm"),
        |thread| format!("telegram:{account}:{chat}:topic:{thread}"),
    );
    Some(Incoming {
        conversation,
        target: Target {
            chat: chat.to_string(),
            thread,
            reply: None,
        },
        author: person(from),
        from_program: from["is_bot"] == json!(true),
        text,
        group: false,
        mentioned: false,
        sent_at: message["date"].as_i64().unwrap_or_default(),
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const TOKEN: &str = "9:stand-in_token";

    fn update(chat: &Value, extra: &Value) -> Value {
        let mut message = json!({
            "message_id": 5,
            "date": 100,
            "from": {"id": 1, "first_name": "Ann", "username": "ann"},
            "chat": chat,
            "text": " hi ",
        });
        for (key, value) in extra.as_object().expect("object") {
            message[key] = value.clone();
        }
        json!({"update_id": 7, "message": message})
    }

    #[test]
    fn a_direct_message_and_one_of_a_topic_are_read() {
        let private = json!({"id": 1, "type": "private"});
        let read = incoming("9", &update(&private, &json!({}))).expect("read");
        assert_eq!(read.conversation, "telegram:9:1:dm");
        assert_eq!(read.text, "hi");
        assert_eq!(read.author.name, "Ann");
        let topic = json!({"is_topic_message": true, "message_thread_id": 44});
        let read = incoming("9", &update(&private, &topic)).expect("read");
        assert_eq!(read.conversation, "telegram:9:1:topic:44");
        assert_eq!(read.target.thread, Some(44));
        assert_eq!(incoming("9", &json!({"update_id": 1})), None);
    }

    #[test]
    fn only_a_token_of_botfather_is_put_in_an_address() {
        assert!(token_is_well_formed(TOKEN));
        for bad in [
            "",
            "9",
            "x:abcdefgh",
            "9:short",
            "9:abc/defgh",
            "9:abcdefgh?x=1",
        ] {
            assert!(!token_is_well_formed(bad), "{bad}");
            assert_eq!(Api::new(bad).me(), Err(Error::Rejected));
        }
    }
}
