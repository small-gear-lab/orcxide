// The calls of the Telegram Bot API and what is read of an update follow Orca (https://github.com/stablyai/orca),
// commit 219953a35e:
//   src/main/telegram/telegram-bot-api.ts
//   src/main/telegram/telegram-api-types.ts
//   src/main/telegram/telegram-addressing.ts
//   src/main/telegram/telegram-router.ts
//   src/main/telegram/telegram-group-privacy.ts
//   src/main/telegram/telegram-media.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Telegram Bot API, called from this computer with the token of the owner's bot. Updates are asked for by long
//! polling, so nothing has to reach this computer. The token is part of the address, which `curl` reads from its
//! input.

use std::io;
use std::path::Path;

use serde_json::{Value, json};

use super::files::Unfetched;
use super::telegram_html;
use super::{Attachment, Incoming, Person, Place, Press, Quoted, Stop, Target};
use crate::http::{self, Request};

/// The most characters of one message.
pub const MOST: usize = 4096;
/// How long Telegram holds a request for updates open, in seconds.
pub const POLL: u32 = 30;
/// How long a file may take to be sent, in seconds.
const UPLOAD: u32 = 120;
/// The most bytes of a picture that Telegram shows.
const PHOTO: u64 = 10 * 1024 * 1024;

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
    /// Group privacy is on: of a group it is given only what names it or replies to it.
    pub privacy: bool,
}

/// What is said while the agent is at work.
const WORKING: &str = "Working on it\u{2026}";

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
        self.answer(method, |curl| http::send(curl, &request))
    }

    /// What Telegram answers to the request that `ask` makes.
    fn answer(
        &self,
        method: &str,
        ask: impl FnOnce(&[&str]) -> io::Result<http::Response>,
    ) -> Result<Value, Error> {
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        // What `curl` says may hold the address, and so the token: only that it failed is told.
        let failed =
            |_: io::Error| Error::Failed(format!("{method}: Telegram could not be reached"));
        let mut response = ask(&curl).map_err(failed)?;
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
                privacy: me["can_read_all_group_messages"] != json!(true),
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
        let mut body =
            json!({"timeout": timeout, "allowed_updates": ["message", "callback_query"]});
        if offset > 0 {
            body["offset"] = json!(offset);
        }
        let result = self.call("getUpdates", &body, timeout + 15)?;
        Ok(result.as_array().cloned().unwrap_or_default())
    }

    /// Send `text`, and give the number of the message.
    pub fn send(&self, target: &Target, text: &str) -> Result<Option<String>, Error> {
        let mut body = json!({"chat_id": chat_id(&target.chat), "text": text});
        if let Some(thread) = target.thread {
            body["message_thread_id"] = json!(thread);
        }
        if let Some(reply) = target.reply.as_ref().and_then(|r| r.parse::<i64>().ok()) {
            body["reply_parameters"] =
                json!({"message_id": reply, "allow_sending_without_reply": true});
        }
        body["text"] = json!(telegram_html::html(text));
        body["parse_mode"] = json!("HTML");
        let sent = match self.call("sendMessage", &body, 60) {
            // What it does not take as formatted goes as it was written.
            Err(Error::Failed(why))
                if why.contains("parse entities") || why.contains("too long") =>
            {
                body["text"] = json!(text);
                body.as_object_mut().map(|body| body.remove("parse_mode"));
                self.call("sendMessage", &body, 60)?
            }
            sent => sent?,
        };
        Ok(sent["message_id"].as_i64().map(|id| id.to_string()))
    }

    /// Say that the agent is at work, quietly, with a Stop button named by `number`.
    pub fn working(&self, target: &Target, number: u64) -> Result<Option<String>, Error> {
        let mut body = json!({
            "chat_id": chat_id(&target.chat),
            "text": WORKING,
            "disable_notification": true,
            "reply_markup": {"inline_keyboard": [[
                {"text": "Stop", "callback_data": format!("s:{number}"), "style": "danger"}
            ]]},
        });
        if let Some(thread) = target.thread {
            body["message_thread_id"] = json!(thread);
        }
        if let Some(reply) = target.reply.as_ref().and_then(|r| r.parse::<i64>().ok()) {
            body["reply_parameters"] =
                json!({"message_id": reply, "allow_sending_without_reply": true});
        }
        let sent = self.call("sendMessage", &body, 10)?;
        Ok(sent["message_id"].as_i64().map(|id| id.to_string()))
    }

    /// Take the message `id` away.
    pub fn delete(&self, target: &Target, id: &str) -> Result<(), Error> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(());
        };
        let body = json!({"chat_id": chat_id(&target.chat), "message_id": id});
        self.call("deleteMessage", &body, 10).map(drop)
    }

    /// Stop the button from turning, with a passing word to who pressed it.
    pub fn toast(&self, id: &str, text: &str) -> Result<(), Error> {
        let body = json!({"callback_query_id": id, "text": text});
        self.call("answerCallbackQuery", &body, 5).map(drop)
    }

    /// Set the reaction of the bot on the message `id`, or take it away.
    pub fn react(&self, target: &Target, id: &str, emoji: Option<&str>) -> Result<(), Error> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(());
        };
        let reaction: Vec<Value> = emoji
            .map(|emoji| json!({"type": "emoji", "emoji": emoji}))
            .into_iter()
            .collect();
        let body =
            json!({"chat_id": chat_id(&target.chat), "message_id": id, "reaction": reaction});
        self.call("setMessageReaction", &body, 5).map(drop)
    }

    /// Send `text` with a button for each of `labels` under it, one in a row.
    pub fn send_choices(
        &self,
        target: &Target,
        text: &str,
        number: u64,
        labels: &[String],
    ) -> Result<Option<String>, Error> {
        let mut body = json!({
            "chat_id": chat_id(&target.chat),
            "text": text,
            "reply_markup": keyboard(number, labels),
        });
        if let Some(thread) = target.thread {
            body["message_thread_id"] = json!(thread);
        }
        if let Some(reply) = target.reply.as_ref().and_then(|r| r.parse::<i64>().ok()) {
            body["reply_parameters"] =
                json!({"message_id": reply, "allow_sending_without_reply": true});
        }
        // Formatted as other messages are, and as it was written where that is not taken.
        body["text"] = json!(telegram_html::html(text));
        body["parse_mode"] = json!("HTML");
        let sent = match self.call("sendMessage", &body, 60) {
            Err(Error::Failed(why))
                if why.contains("parse entities") || why.contains("too long") =>
            {
                body["text"] = json!(text);
                body.as_object_mut().map(|body| body.remove("parse_mode"));
                self.call("sendMessage", &body, 60)?
            }
            sent => sent?,
        };
        Ok(sent["message_id"].as_i64().map(|id| id.to_string()))
    }

    /// Send what an agent asks, with two buttons in a row; those of an approval look like what they do.
    pub fn send_prompt(
        &self,
        target: &Target,
        text: &str,
        number: u64,
        labels: &[String],
        approval: bool,
    ) -> Result<Option<String>, Error> {
        let mut body = json!({
            "chat_id": chat_id(&target.chat),
            "text": text.chars().take(MOST / 2).collect::<String>(),
            "reply_markup": prompt_keyboard(number, labels, approval),
        });
        if let Some(thread) = target.thread {
            body["message_thread_id"] = json!(thread);
        }
        if let Some(reply) = target.reply.as_ref().and_then(|r| r.parse::<i64>().ok()) {
            body["reply_parameters"] =
                json!({"message_id": reply, "allow_sending_without_reply": true});
        }
        let sent = self.call("sendMessage", &body, 60)?;
        Ok(sent["message_id"].as_i64().map(|id| id.to_string()))
    }

    /// Rewrite the message of a prompt, which loses its buttons.
    pub fn edit_prompt(&self, target: &Target, id: &str, text: &str) -> Result<(), Error> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(());
        };
        // The status is at the end, and stays.
        let over = text.chars().count().saturating_sub(MOST / 2);
        let body = json!({
            "chat_id": chat_id(&target.chat),
            "message_id": id,
            "text": text.chars().skip(over).collect::<String>(),
        });
        self.call("editMessageText", &body, 30).map(drop)
    }

    /// Stop the button from turning, and say `text` to who pressed it.
    pub fn answer_callback(&self, id: &str, text: Option<&str>) -> Result<(), Error> {
        let mut body = json!({"callback_query_id": id});
        if let Some(text) = text {
            body["text"] = json!(text);
            body["show_alert"] = json!(true);
        }
        self.call("answerCallbackQuery", &body, 5).map(drop)
    }

    /// Leave under the message `id` only the chosen button, with a check mark.
    pub fn edit_choices(
        &self,
        target: &Target,
        id: &str,
        number: u64,
        label: &str,
    ) -> Result<(), Error> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(());
        };
        let body = json!({
            "chat_id": chat_id(&target.chat),
            "message_id": id,
            "reply_markup": keyboard(number, &[format!("\u{2713} {label}")]),
        });
        self.call("editMessageReplyMarkup", &body, 30).map(drop)
    }

    /// The bytes of the file `key`, at most `limit` of them.
    pub fn download(&self, key: &str, limit: u64) -> Result<Vec<u8>, Unfetched> {
        let file =
            self.call("getFile", &json!({"file_id": key}), 30)
                .map_err(|error| match error {
                    Error::Failed(why) if why.to_ascii_lowercase().contains("file is too big") => {
                        Unfetched::TooLarge
                    }
                    _ => Unfetched::Failed,
                })?;
        if file["file_size"].as_u64().is_some_and(|size| size > limit) {
            return Err(Unfetched::TooLarge);
        }
        // It is part of the address, which also holds the token.
        let path = file["file_path"]
            .as_str()
            .filter(|path| !path.contains("..") && !path.contains(['?', '#']))
            .ok_or(Unfetched::Failed)?;
        let request = Request {
            method: "GET",
            url: format!("{}/file/bot{}/{path}", self.base, self.token),
            seconds: Some(UPLOAD),
            ..Request::default()
        };
        let curl: Vec<&str> = self.curl.iter().map(String::as_str).collect();
        let mut response = http::send(&curl, &request).map_err(|_| Unfetched::Failed)?;
        if response.status != 200 {
            return Err(Unfetched::Failed);
        }
        response.bytes(limit)
    }

    /// Send the file at `file` as `name`, with `caption` under it. A picture is shown, and goes as a file when
    /// Telegram refuses it so.
    pub fn send_attachment(
        &self,
        target: &Target,
        file: &Path,
        name: &str,
        caption: &str,
    ) -> Result<Option<String>, Error> {
        let small = std::fs::metadata(file).is_ok_and(|m| m.len() <= PHOTO);
        if super::is_picture(name)
            && small
            && let Ok(sent) = self.upload("sendPhoto", "photo", target, file, name, caption)
        {
            return Ok(sent);
        }
        self.upload("sendDocument", "document", target, file, name, caption)
    }

    fn upload(
        &self,
        method: &str,
        field: &str,
        target: &Target,
        file: &Path,
        name: &str,
        caption: &str,
    ) -> Result<Option<String>, Error> {
        if !token_is_well_formed(&self.token) {
            return Err(Error::Rejected);
        }
        let mut fields = vec![("chat_id", target.chat.clone())];
        if let Some(thread) = target.thread {
            fields.push(("message_thread_id", thread.to_string()));
        }
        if let Some(reply) = target.reply.as_ref().and_then(|r| r.parse::<i64>().ok()) {
            let reply = json!({"message_id": reply, "allow_sending_without_reply": true});
            fields.push(("reply_parameters", reply.to_string()));
        }
        if !caption.is_empty() {
            fields.push(("caption", caption.to_owned()));
        }
        let request = Request {
            method: "POST",
            url: format!("{}/bot{}/{method}", self.base, self.token),
            seconds: Some(UPLOAD),
            ..Request::default()
        };
        let upload = http::Upload { field, file, name };
        let sent = self.answer(method, |curl| {
            http::send_form(curl, &request, &fields, upload)
        })?;
        Ok(sent["message_id"].as_i64().map(|id| id.to_string()))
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

/// Where `text` names `@username`, as a whole word.
fn mentions(text: &str, username: &str) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let target = format!("@{}", username.to_ascii_lowercase());
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    lower
        .match_indices(&target)
        .filter(|(at, found)| {
            let before = lower[..*at].chars().next_back();
            let after = lower[at + found.len()..].chars().next();
            // A command picked in a group gets the name written onto it, as in `/new@bot`.
            let command = lower[..*at].trim_start().starts_with('/');
            before.is_none_or(|c| !(word(c) || c == '/') || (command && word(c)))
                && !after.is_some_and(word)
        })
        .map(|(at, found)| (at, at + found.len()))
        .collect()
}

fn without_mentions(text: &str, username: &str) -> String {
    let mut out = String::new();
    let mut from = 0;
    for (at, end) in mentions(text, username) {
        out.push_str(&text[from..at]);
        from = end;
    }
    out.push_str(&text[from..]);
    out.trim().to_owned()
}

/// What a message that is replied to says.
fn quoted(replied: &Value) -> Option<Quoted> {
    let text = replied["text"]
        .as_str()
        .or_else(|| replied["caption"].as_str())?;
    let from = replied.get("from")?;
    Some(Quoted {
        author: person(from),
        from_program: from["is_bot"] == json!(true),
        text: text.to_owned(),
    })
}

/// The files of `message`.
fn attachments(message: &Value, id: &str) -> Vec<Attachment> {
    let mut files = Vec::new();
    let file = |value: &Value, name: String, mime: &str, picture: bool| {
        Some(Attachment {
            key: value["file_id"].as_str()?.to_owned(),
            name,
            mime: mime.to_owned(),
            size: value["file_size"].as_u64(),
            picture,
        })
    };
    // A photo comes in several sizes: the largest is taken.
    let largest = message["photo"].as_array().and_then(|sizes| {
        sizes.iter().max_by_key(|size| {
            let area =
                || size["width"].as_u64().unwrap_or(0) * size["height"].as_u64().unwrap_or(0);
            size["file_size"].as_u64().unwrap_or_else(area)
        })
    });
    if let Some(photo) = largest {
        files.extend(file(photo, format!("photo-{id}.jpg"), "image/jpeg", true));
    }
    for (kind, name, mime) in [
        ("document", format!("file-{id}"), "application/octet-stream"),
        ("voice", format!("voice-{id}.ogg"), "audio/ogg"),
        ("audio", format!("audio-{id}.mp3"), "audio/mpeg"),
        ("video", format!("video-{id}.mp4"), "video/mp4"),
        ("video_note", format!("video-note-{id}.mp4"), "video/mp4"),
    ] {
        if let Some(value) = message.get(kind) {
            let given = value["file_name"].as_str().filter(|n| !n.is_empty());
            let name = given.map_or(name, str::to_owned);
            let mime = value["mime_type"].as_str().unwrap_or(mime);
            files.extend(file(value, name, mime, false));
        }
    }
    files
}

fn keyboard(number: u64, labels: &[String]) -> Value {
    let rows: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            json!([{"text": label, "callback_data": format!("c:{number}:{index}")}])
        })
        .collect();
    json!({"inline_keyboard": rows})
}

fn prompt_keyboard(number: u64, labels: &[String], approval: bool) -> Value {
    let buttons: Vec<Value> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let label: String = label.chars().take(64).collect();
            let mut button = json!({"text": label, "callback_data": format!("c:{number}:{index}")});
            if approval {
                button["style"] = json!(if index == 0 { "success" } else { "danger" });
            }
            button
        })
        .collect();
    let rows: Vec<&[Value]> = buttons.chunks(2).collect();
    json!({"inline_keyboard": rows})
}

/// The press of a Stop button that `update` tells of.
pub fn stop_pressed(update: &Value) -> Option<Stop> {
    let query = update.get("callback_query")?;
    Some(Stop {
        id: query["id"].as_str()?.to_owned(),
        number: query["data"].as_str()?.strip_prefix("s:")?.parse().ok()?,
        chat: query["message"]["chat"]["id"].as_i64()?.to_string(),
        person: query["from"]["id"].as_i64()?.to_string(),
    })
}

/// The press of a button that `update` tells of, to the bot `account` called `username`.
pub fn pressed(account: &str, username: &str, update: &Value) -> Option<Press> {
    let query = update.get("callback_query")?;
    let mut data = query["data"].as_str()?.strip_prefix("c:")?.split(':');
    let number = data.next()?.parse().ok()?;
    let index = data.next()?.parse().ok()?;
    // Read as a message of the presser that answers the one with the buttons, which is the bot's. Telegram dates a
    // message that it no longer shows the bot 0.
    let buttons = &query["message"];
    if buttons["date"].as_i64().unwrap_or_default() == 0 {
        return None;
    }
    let mut message = buttons.clone();
    message["from"] = query["from"].clone();
    message["text"] = json!("pressed");
    message["reply_to_message"] = buttons.clone();
    for field in [
        "caption",
        "forward_origin",
        "photo",
        "document",
        "reply_markup",
    ] {
        if let Some(fields) = message.as_object_mut() {
            fields.remove(field);
        }
    }
    let message = incoming(account, username, &json!({"message": message}))?;
    Some(Press {
        id: query["id"].as_str()?.to_owned(),
        number,
        index,
        message,
    })
}

/// The message of `update` to the bot `account` called `username`, when it is one that orcxide reads.
pub fn incoming(account: &str, username: &str, update: &Value) -> Option<Incoming> {
    let message = update.get("message")?;
    let from = message.get("from")?;
    let chat = &message["chat"];
    let group = match chat["type"].as_str()? {
        "private" => false,
        "group" | "supergroup" => true,
        _ => return None,
    };
    let chat = chat["id"].as_i64()?;
    let id = message["message_id"].as_i64()?.to_string();
    // The first topic of a forum is the group itself.
    let thread = (message["is_topic_message"] == json!(true))
        .then(|| message["message_thread_id"].as_i64())
        .flatten()
        .filter(|&thread| thread != 1);
    // Every message of a topic replies to the one that made it, which is no reply.
    let replied = message
        .get("reply_to_message")
        .filter(|replied| thread.is_none() || replied["message_id"].as_i64() != thread);
    let answers = replied
        .and_then(|replied| replied["message_id"].as_i64())
        .map(|id| id.to_string());
    let answered = replied.and_then(|replied| replied["from"]["id"].as_i64());
    let to_the_bot = answered.is_some_and(|by| by.to_string() == account);
    let text = message["text"]
        .as_str()
        .or_else(|| message["caption"].as_str());
    let text = text.unwrap_or_default().trim();
    // Somebody else's words address no one.
    let forwarded = message.get("forward_origin").is_some();
    let named = to_the_bot || (!forwarded && !mentions(text, username).is_empty());
    let opens_with_another = text.strip_prefix('@').is_some_and(|rest| {
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        !name.is_empty() && !name.eq_ignore_ascii_case(username)
    });
    let text = if group {
        without_mentions(text, username)
    } else {
        text.to_owned()
    };
    let files = attachments(message, &id);
    if text.is_empty() && files.is_empty() {
        return None;
    }
    let place = match () {
        () if !group => Place::Direct,
        () if named => Place::Named,
        () if answered.is_some() || opens_with_another => Place::ToOther,
        () => Place::Unnamed,
    };
    let conversation = match thread {
        Some(thread) => format!("telegram:{account}:{chat}:topic:{thread}"),
        None if group => format!("telegram:{account}:{chat}:chain:{id}"),
        None => format!("telegram:{account}:{chat}:dm"),
    };
    Some(Incoming {
        conversation,
        target: Target {
            chat: chat.to_string(),
            thread,
            reply: group.then(|| id.clone()),
        },
        id,
        answers: answers.filter(|_| group),
        quoted: replied.and_then(quoted),
        author: person(from),
        from_program: from["is_bot"] == json!(true),
        text,
        place,
        sent_at: message["date"].as_i64().unwrap_or_default(),
        files,
        note: None,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn a_press_of_a_button_is_read_as_a_message_of_the_presser() {
        let buttons = json!({"message_id": 5, "date": 10, "text": "Go on?",
            "chat": {"id": -7, "type": "supergroup"}, "from": {"id": 9, "is_bot": true}});
        let update = json!({"callback_query": {"id": "q", "data": "c:3:1",
            "from": {"id": 1, "first_name": "A"}, "message": buttons}});
        let press = pressed("9", "scout_bot", &update).expect("read");
        assert_eq!((press.number, press.index), (3, 1));
        assert_eq!(press.message.author.id, "1");
        assert_eq!(press.message.answers.as_deref(), Some("5"));
        assert_eq!(press.message.place, Place::Named);
        assert!(pressed("9", "scout_bot", &json!({"message": buttons})).is_none());
    }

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
        let read = incoming("9", "scout_bot", &update(&private, &json!({}))).expect("read");
        assert_eq!(read.conversation, "telegram:9:1:dm");
        assert_eq!(read.text, "hi");
        assert_eq!(read.author.name, "Ann");
        let topic = json!({"is_topic_message": true, "message_thread_id": 44});
        let read = incoming("9", "scout_bot", &update(&private, &topic)).expect("read");
        assert_eq!(read.conversation, "telegram:9:1:topic:44");
        assert_eq!(read.target.thread, Some(44));
        assert_eq!(incoming("9", "scout_bot", &json!({"update_id": 1})), None);
    }

    #[test]
    fn a_group_message_is_for_the_bot_when_it_names_it_or_replies_to_it() {
        let group = json!({"id": -100, "type": "supergroup"});
        let read =
            |extra: Value| incoming("9", "scout_bot", &update(&group, &extra)).expect("read");
        let plain = read(json!({}));
        assert_eq!(plain.place, Place::Unnamed);
        assert_eq!(plain.conversation, "telegram:9:-100:chain:5");
        assert_eq!(plain.target.reply.as_deref(), Some("5"));
        let named = read(json!({"text": "@Scout_Bot what changed?"}));
        assert_eq!(named.place, Place::Named);
        assert_eq!(named.text, "what changed?");
        assert_eq!(
            read(json!({"text": "/new@scout_bot go"})).place,
            Place::Named
        );
        for other in [
            "@scout_bots hi",
            "see x.com/@scout_bot",
            "mail@scout_bot.example",
        ] {
            assert_ne!(read(json!({"text": other})).place, Place::Named, "{other}");
        }
        assert_eq!(read(json!({"text": "@ann look"})).place, Place::ToOther);
        let replied = read(json!({"reply_to_message": {"message_id": 3, "from": {"id": 9}}}));
        assert_eq!(replied.place, Place::Named);
        assert_eq!(replied.answers.as_deref(), Some("3"));
        let elsewhere = read(json!({"reply_to_message": {"message_id": 3, "from": {"id": 2}}}));
        assert_eq!(elsewhere.place, Place::ToOther);
        // What a message of a topic replies to by itself is the start of the topic.
        let topic = read(json!({"is_topic_message": true, "message_thread_id": 44,
            "reply_to_message": {"message_id": 44, "from": {"id": 9}}}));
        assert_eq!(topic.place, Place::Unnamed);
        assert_eq!(topic.conversation, "telegram:9:-100:topic:44");
    }

    #[test]
    fn a_file_is_sent_as_a_form_to_its_chat() {
        let directory = std::env::temp_dir().join(format!("orcxide-upload-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("directory");
        let file = directory.join("a \"b\";c");
        std::fs::write(&file, "the bytes").expect("write");
        let answer = r#"{"ok":true,"result":{"message_id":7}}"#;
        let (base, asked) = crate::chat_apps::tests::stand_server(vec![answer.to_owned()]);
        let target = Target {
            chat: "-100".to_owned(),
            thread: Some(4),
            reply: None,
        };
        let sent =
            Api::at(&base, TOKEN).send_attachment(&target, &file, "reply.md", "@start; here");
        assert_eq!(sent, Ok(Some("7".to_owned())));
        let asked = asked.join().expect("server");
        assert!(
            asked[0].starts_with("POST /bot9:stand-in_token/sendDocument "),
            "{asked:?}"
        );
        for part in [
            "name=\"chat_id\"",
            "-100",
            "name=\"message_thread_id\"",
            "@start; here",
            "filename=\"reply.md\"",
            "the bytes",
        ] {
            assert!(asked[0].contains(part), "{part}: {asked:?}");
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_photo_and_a_document_are_read_with_or_without_words() {
        let private = json!({"id": 1, "type": "private"});
        let extra = json!({"text": null, "caption": "see", "photo": [
            {"file_id": "small", "width": 1, "height": 1},
            {"file_id": "big", "width": 9, "height": 9},
        ]});
        let read = incoming("9", "scout_bot", &update(&private, &extra)).expect("read");
        assert_eq!(
            (read.text.as_str(), read.files[0].key.as_str()),
            ("see", "big")
        );
        assert_eq!(read.files[0].name, "photo-5.jpg");
        assert!(read.files[0].picture);
        let extra = json!({"text": null, "document": {"file_id": "d", "file_name": "a.pdf",
            "mime_type": "application/pdf", "file_size": 3}});
        let read = incoming("9", "scout_bot", &update(&private, &extra)).expect("read");
        assert_eq!(read.text, "");
        assert_eq!(read.files[0].name, "a.pdf");
        assert_eq!(read.files[0].size, Some(3));
        let sticker = json!({"text": null, "sticker": {"file_id": "s"}});
        assert_eq!(
            incoming("9", "scout_bot", &update(&private, &sticker)),
            None
        );
    }

    #[test]
    fn a_file_is_fetched_from_where_telegram_says() {
        let found = r#"{"ok":true,"result":{"file_path":"documents/a.txt","file_size":5}}"#;
        let answers = vec![found.to_owned(), "hello".to_owned()];
        let (base, asked) = crate::chat_apps::tests::stand_server(answers);
        assert_eq!(
            Api::at(&base, TOKEN).download("d", 10),
            Ok(b"hello".to_vec())
        );
        let asked = asked.join().expect("server");
        assert!(
            asked[1].starts_with("GET /file/bot9:stand-in_token/documents/a.txt "),
            "{asked:?}"
        );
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
