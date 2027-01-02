// The calls of the Feishu/Lark Open API, its long connection and the frames on it follow Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/lark/lark-http-transport.ts
//   src/main/lark/lark-rest-client.ts
//   src/main/lark/lark-ws-endpoint.ts
//   src/main/lark/lark-ws-client.ts
//   src/main/lark/lark-pbbp2.ts
//   src/main/lark/lark-ws-events.ts
//   src/main/lark/lark-register-client.ts
//   src/shared/connector-bot-lark-contract.ts
//   src/main/lark/lark-attachments.ts
//   src/main/lark/lark-chat-members.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Open API of Feishu and Lark, called from this computer with the credentials of the owner's app. Events come
//! over a connection that this computer opens, so nothing has to reach it.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use super::files::Unfetched;
use super::{Attachment, Card, Incoming, Person, Place, Target};
use crate::http::{self, Request};

/// The most characters of one message.
pub const MOST: usize = 4000;
/// How long a file may take to be sent, in seconds.
const UPLOAD: u32 = 120;
/// The reactions that were put on messages that were picked up: by app and message.
static PICKED: Mutex<BTreeMap<(String, String), String>> = Mutex::new(BTreeMap::new());
/// The most bytes of a picture that Feishu/Lark shows.
const PICTURE: u64 = 10 * 1024 * 1024;
/// The codes that say the access token is no longer taken.
const EXPIRED: [i64; 3] = [99_991_661, 99_991_663, 99_991_664];
/// The codes that say the credentials are not taken.
const REFUSED: [i64; 6] = [
    10_003,
    10_014,
    20_001,
    99_991_660,
    99_991_665,
    1_000_040_345,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Feishu,
    Lark,
}

impl Region {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::Lark => "lark",
        }
    }

    pub fn of(key: &str) -> Self {
        if key == "lark" {
            Self::Lark
        } else {
            Self::Feishu
        }
    }

    pub const fn open_api(self) -> &'static str {
        match self {
            Self::Feishu => "https://open.feishu.cn",
            Self::Lark => "https://open.larksuite.com",
        }
    }

    pub const fn accounts(self) -> &'static str {
        match self {
            Self::Feishu => "https://accounts.feishu.cn",
            Self::Lark => "https://accounts.larksuite.com",
        }
    }

    pub const fn console(self) -> &'static str {
        match self {
            Self::Feishu => "https://open.feishu.cn/app",
            Self::Lark => "https://open.larksuite.com/app",
        }
    }
}

/// What a new app is asked for, as the developer console takes it in one paste.
pub const SCOPES: [&str; 12] = [
    "im:message:send_as_bot",
    "im:message:update",
    "im:message.p2p_msg:readonly",
    "im:message.group_at_msg:readonly",
    "im:message.group_at_msg.include_bot:readonly",
    "im:message:readonly",
    "im:message.reactions:write_only",
    "im:resource",
    "im:chat:read",
    "im:chat.members:read",
    "im:chat.members:bot_access",
    "im:message.group_msg",
];

pub fn permissions_json() -> String {
    let json = json!({"scopes": {"tenant": SCOPES, "user": []}});
    serde_json::to_string_pretty(&json).unwrap_or_default()
}

/// Whether `id` is shaped as an App ID, which Feishu and Lark require to open the long connection.
pub fn app_id_is_well_formed(id: &str) -> bool {
    id.strip_prefix("cli_")
        .is_some_and(|rest| rest.len() == 16 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The App ID and the App Secret are not taken.
    Rejected,
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => write!(out, "the credentials were not accepted"),
            Self::Failed(why) => write!(out, "{why}"),
        }
    }
}

/// The bot of an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotInfo {
    pub open_id: String,
    pub name: String,
}

/// Where the long connection is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub url: String,
    pub service: u64,
    pub ping: Duration,
}

#[derive(Debug)]
pub struct Api {
    base: String,
    app: String,
    secret: String,
    /// The access token and until when it is used.
    token: Mutex<Option<(String, Instant)>>,
    /// The names of the members of the chats that were asked about.
    members: Mutex<HashMap<String, Members>>,
}

/// Who is in a chat, by `open_id`.
#[derive(Debug)]
struct Members {
    /// When they were asked for.
    at: Instant,
    names: HashMap<String, String>,
}

/// How soon the members of a chat are asked for again, for someone who was not among them.
const MEMBERS_AGAIN: Duration = Duration::from_secs(60);
/// The most pages of members that are read, and the most chats that are remembered.
const MEMBER_PAGES: usize = 5;
const MEMBER_CHATS: usize = 100;

impl Api {
    pub fn new(region: Region, app: &str, secret: &str) -> Self {
        Self::at(region.open_api(), app, secret)
    }

    /// Tests call a stand-in at `base`.
    pub fn at(base: &str, app: &str, secret: &str) -> Self {
        Self {
            base: base.to_owned(),
            app: app.to_owned(),
            secret: secret.to_owned(),
            token: Mutex::new(None),
            members: Mutex::default(),
        }
    }

    /// What the person `open_id` of the chat `chat` is called. Events say no name: the members of the chat are read.
    pub fn member_name(&self, chat: &str, open_id: &str) -> Option<String> {
        if !well_formed_id(chat) {
            return None;
        }
        let mut kept = self.members.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = kept.get(chat) {
            if let Some(name) = known.names.get(open_id) {
                return Some(name.clone());
            }
            if known.at.elapsed() < MEMBERS_AGAIN {
                return None;
            }
        }
        // What cannot be read is not asked for again at once either.
        let names = self.members_of(chat).unwrap_or_default();
        let found = names.get(open_id).cloned();
        if kept.len() >= MEMBER_CHATS {
            kept.clear();
        }
        let at = Instant::now();
        kept.insert(chat.to_owned(), Members { at, names });
        found
    }

    fn members_of(&self, chat: &str) -> Result<HashMap<String, String>, Error> {
        let mut names = HashMap::new();
        let mut page = String::new();
        // An app that may not list the bots of a chat still lists its people.
        let mut path = format!("/open-apis/im/v1/chats/{chat}/members/list");
        for _ in 0..MEMBER_PAGES {
            let query = format!("?member_id_type=open_id&page_size=100{page}");
            let answer = match self.authed("GET", &format!("{path}{query}"), None) {
                Err(_) if path.ends_with("/list") && page.is_empty() => {
                    path = format!("/open-apis/im/v1/chats/{chat}/members");
                    self.authed("GET", &format!("{path}{query}"), None)?
                }
                answer => answer?,
            };
            let data = &answer["data"];
            let lists = ["items", "users", "bots"];
            for member in lists
                .iter()
                .filter_map(|key| data[*key].as_array())
                .flatten()
            {
                if let Some(id) = member["member_id"].as_str()
                    && let Some(name) = member["name"].as_str()
                    && !name.is_empty()
                    && name != id
                {
                    names.insert(id.to_owned(), name.to_owned());
                }
            }
            match data["page_token"].as_str() {
                Some(next) if data["has_more"] == json!(true) && well_formed_id(next) => {
                    page = format!("&page_token={next}");
                }
                _ => break,
            }
        }
        Ok(names)
    }

    fn request(
        &self,
        method: &'static str,
        path: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Result<(u16, Value), Error> {
        let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
        if let Some(token) = token {
            headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
        }
        let request = Request {
            method,
            url: format!("{}{path}", self.base),
            headers,
            body: body.map(Value::to_string),
            seconds: Some(30),
            resolve: None,
        };
        call(&request)
    }

    /// The access token of the app, asked for again before it runs out.
    fn token(&self) -> Result<String, Error> {
        if let Some((token, until)) = &*self.token.lock().unwrap_or_else(PoisonError::into_inner)
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        self.new_token()
    }

    fn new_token(&self) -> Result<String, Error> {
        let body = json!({"app_id": self.app, "app_secret": self.secret});
        let path = "/open-apis/auth/v3/tenant_access_token/internal";
        let (status, answer) = self.request("POST", path, None, Some(&body))?;
        let Some(token) = answer["tenant_access_token"].as_str() else {
            return Err(refusal(status, &answer));
        };
        let lasts = answer["expire"].as_u64().unwrap_or(7200);
        let until = Instant::now() + Duration::from_secs(lasts - (lasts / 5).min(300));
        *self.token.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((token.to_owned(), until));
        Ok(token.to_owned())
    }

    fn authed(
        &self,
        method: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        let mut again = true;
        loop {
            let token = self.token()?;
            let (status, answer) = self.request(method, path, Some(&token), body)?;
            let code = answer["code"].as_i64();
            if (200..300).contains(&status) && code.unwrap_or_default() == 0 {
                return Ok(answer);
            }
            if again && code.is_some_and(|code| EXPIRED.contains(&code)) {
                again = false;
                *self.token.lock().unwrap_or_else(PoisonError::into_inner) = None;
                continue;
            }
            return Err(refusal(status, &answer));
        }
    }

    pub fn bot(&self) -> Result<BotInfo, Error> {
        let answer = self.authed("GET", "/open-apis/bot/v3/info", None)?;
        let bot = if answer["bot"].is_object() {
            &answer["bot"]
        } else {
            &answer["data"]["bot"]
        };
        // An app without the Bot feature has none.
        let none = || Error::Failed("the app has no bot: enable Bot under Add Features".to_owned());
        let open_id = bot["open_id"].as_str().ok_or_else(none)?;
        Ok(BotInfo {
            open_id: open_id.to_owned(),
            name: bot["app_name"].as_str().unwrap_or_default().to_owned(),
        })
    }

    /// Put on the message `id` the reaction that says it was picked up, or take it away. Which reaction to take
    /// away is kept in memory, as Orca keeps it.
    pub fn pickup(&self, id: &str, on: bool) -> Result<(), Error> {
        if !well_formed_id(id) {
            return Ok(());
        }
        let path = format!("/open-apis/im/v1/messages/{id}/reactions");
        let key = (self.app.clone(), id.to_owned());
        let kept = || PICKED.lock().unwrap_or_else(PoisonError::into_inner);
        if on {
            let body = json!({"reaction_type": {"emoji_type": "OnIt"}});
            let answer = self.authed("POST", &path, Some(&body))?;
            if let Some(reaction) = answer["data"]["reaction_id"].as_str() {
                let mut kept = kept();
                // What is never answered must not pile up.
                if kept.len() >= 500 {
                    kept.clear();
                }
                kept.insert(key, reaction.to_owned());
            }
            return Ok(());
        }
        let reaction = kept().remove(&key);
        if let Some(reaction) = reaction.filter(|r| well_formed_id(r)) {
            self.authed("DELETE", &format!("{path}/{reaction}"), None)?;
        }
        Ok(())
    }

    /// Send `text` to the chat of `target`, or as a reply to its message, and give the number of the message.
    pub fn send(&self, target: &Target, text: &str) -> Result<Option<String>, Error> {
        self.send_content(target, "text", &json!({"text": text}))
    }

    /// Send what an agent asks as a card with a button for each answer.
    pub fn send_prompt(
        &self,
        target: &Target,
        number: u64,
        card: &Card,
    ) -> Result<Option<String>, Error> {
        let choices = Some((number, card.labels.as_slice()));
        let card = prompt_card(&card.title, &card.body, choices, card.approval);
        self.send_content(target, "interactive", &card)
    }

    /// Rewrite the card `message` of a prompt, which loses its buttons.
    pub fn edit_prompt(&self, message: &str, title: &str, status: &str) -> Result<(), Error> {
        if !well_formed_id(message) {
            return Ok(());
        }
        let content = prompt_card(title, status, None, false).to_string();
        let path = format!("/open-apis/im/v1/messages/{message}");
        self.authed("PATCH", &path, Some(&json!({"content": content})))
            .map(drop)
    }

    /// Send a message of the kind `kind` that holds `content`.
    fn send_content(
        &self,
        target: &Target,
        kind: &str,
        content: &Value,
    ) -> Result<Option<String>, Error> {
        let mut body = json!({"msg_type": kind, "content": content.to_string()});
        let path = match &target.reply {
            Some(reply) if well_formed_id(reply) => {
                if target.thread.is_some() {
                    body["reply_in_thread"] = json!(true);
                }
                format!("/open-apis/im/v1/messages/{reply}/reply")
            }
            _ => {
                body["receive_id"] = json!(target.chat);
                // The owner who has not written yet is reached by their own id.
                let kind = if target.chat.starts_with("ou_") {
                    "open_id"
                } else {
                    "chat_id"
                };
                format!("/open-apis/im/v1/messages?receive_id_type={kind}")
            }
        };
        let answer = self.authed("POST", &path, Some(&body))?;
        Ok(answer["data"]["message_id"].as_str().map(str::to_owned))
    }

    /// The bytes of `file` of the message `message`, at most `limit` of them.
    pub fn download(
        &self,
        message: &str,
        file: &Attachment,
        limit: u64,
    ) -> Result<Vec<u8>, Unfetched> {
        if !well_formed_id(message) || !well_formed_id(&file.key) {
            return Err(Unfetched::Failed);
        }
        let kind = if file.picture { "image" } else { "file" };
        let token = self.token().map_err(|_| Unfetched::Failed)?;
        let request = Request {
            method: "GET",
            url: format!(
                "{}/open-apis/im/v1/messages/{message}/resources/{}?type={kind}",
                self.base, file.key
            ),
            headers: vec![("Authorization".to_owned(), format!("Bearer {token}"))],
            seconds: Some(UPLOAD),
            ..Request::default()
        };
        let mut response = http::send(&["curl"], &request).map_err(|_| Unfetched::Failed)?;
        if response.status == 200 {
            return response.bytes(limit);
        }
        let told = response.text(64 * 1024).unwrap_or_default();
        let answer: Value = serde_json::from_str(&told).unwrap_or_default();
        Err(if answer["code"] == json!(234_037) {
            Unfetched::TooLarge
        } else {
            Unfetched::Failed
        })
    }

    /// Upload the file at `file` and send it to the chat of `target` as `name`.
    pub fn send_file(
        &self,
        target: &Target,
        file: &Path,
        name: &str,
    ) -> Result<Option<String>, Error> {
        let small = std::fs::metadata(file).is_ok_and(|m| m.len() <= PICTURE);
        if super::is_picture(name) && small {
            let fields = [("image_type", "message".to_owned())];
            let path = "/open-apis/im/v1/images";
            let uploaded = self.upload(path, &fields, "image", file, name);
            let key = uploaded
                .ok()
                .and_then(|answer| answer["data"]["image_key"].as_str().map(str::to_owned));
            if let Some(key) = key {
                return self.send_content(target, "image", &json!({"image_key": key}));
            }
        }
        let fields = [
            ("file_type", "stream".to_owned()),
            ("file_name", name.to_owned()),
        ];
        let answer = self.upload("/open-apis/im/v1/files", &fields, "file", file, name)?;
        let none = || Error::Failed("the file upload returned no file key".to_owned());
        let key = answer["data"]["file_key"].as_str().ok_or_else(none)?;
        self.send_content(target, "file", &json!({"file_key": key}))
    }

    fn upload(
        &self,
        path: &str,
        fields: &[(&str, String)],
        field: &str,
        file: &Path,
        name: &str,
    ) -> Result<Value, Error> {
        let token = self.token()?;
        let request = Request {
            method: "POST",
            url: format!("{}{path}", self.base),
            headers: vec![("Authorization".to_owned(), format!("Bearer {token}"))],
            seconds: Some(UPLOAD),
            ..Request::default()
        };
        let upload = http::Upload { field, file, name };
        let (status, answer) = told(http::send_form(&["curl"], &request, fields, upload))?;
        if (200..300).contains(&status) && answer["code"].as_i64().unwrap_or_default() == 0 {
            Ok(answer)
        } else {
            Err(refusal(status, &answer))
        }
    }

    /// Where to open the long connection now.
    pub fn endpoint(&self) -> Result<Endpoint, Error> {
        let body = json!({"AppID": self.app, "AppSecret": self.secret});
        let (status, answer) = self.request("POST", "/callback/ws/endpoint", None, Some(&body))?;
        let data = &answer["data"];
        match (answer["code"].as_i64(), data["URL"].as_str()) {
            (Some(0), Some(url)) => Ok(Endpoint {
                url: url.to_owned(),
                service: url
                    .split(['?', '&'])
                    .find_map(|part| part.strip_prefix("service_id="))
                    .and_then(|id| id.parse().ok())
                    .unwrap_or_default(),
                ping: Duration::from_secs(
                    data["ClientConfig"]["PingInterval"]
                        .as_u64()
                        .filter(|&seconds| seconds > 0)
                        .unwrap_or(120),
                ),
            }),
            _ => Err(refusal(status, &answer)),
        }
    }
}

/// Whether `id` can stand in an address.
fn well_formed_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn call(request: &Request) -> Result<(u16, Value), Error> {
    told(http::send(&["curl"], request))
}

/// The status and the JSON of an answer.
fn told(response: io::Result<http::Response>) -> Result<(u16, Value), Error> {
    let failed = |_: io::Error| Error::Failed("Feishu/Lark could not be reached".to_owned());
    let mut response = response.map_err(failed)?;
    let text = response.text(16 * 1024 * 1024).map_err(failed)?;
    Ok((
        response.status,
        serde_json::from_str(&text).unwrap_or_default(),
    ))
}

fn refusal(status: u16, answer: &Value) -> Error {
    let code = answer["code"].as_i64();
    if status == 401 || code.is_some_and(|code| REFUSED.contains(&code)) {
        return Error::Rejected;
    }
    Error::Failed(format!(
        "Feishu/Lark answered HTTP {status}, code {}: {}",
        code.map_or_else(|| "none".to_owned(), |code| code.to_string()),
        answer["msg"].as_str().unwrap_or("no message")
    ))
}

/// The login that a person finishes by scanning a code: it makes an app with the permissions that are needed.
#[derive(Debug, Clone)]
pub struct Registration {
    pub device: String,
    pub url: String,
    pub interval: Duration,
    pub until: Instant,
    pub region: Region,
    /// Whose accounts server knows the code: Feishu's, until it says that the person is on Lark.
    pub ask: Region,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Polled {
    Pending,
    /// The person is on Lark: ask its server from now on.
    OnLark,
    Done {
        app: String,
        secret: String,
        region: Region,
        owner: Option<Person>,
    },
    Expired,
    Denied,
    Failed(String),
}

/// The addresses of the accounts servers, which tests replace.
#[derive(Debug, Clone)]
pub struct Accounts {
    pub feishu: String,
    pub lark: String,
}

impl Default for Accounts {
    fn default() -> Self {
        Self {
            feishu: Region::Feishu.accounts().to_owned(),
            lark: Region::Lark.accounts().to_owned(),
        }
    }
}

fn form(values: &[(&str, &str)]) -> String {
    values
        .iter()
        .map(|(key, value)| format!("{key}={}", encoded(value)))
        .collect::<Vec<_>>()
        .join("&")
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

impl Accounts {
    fn post(&self, region: Region, values: &[(&str, &str)]) -> Result<(u16, Value), Error> {
        let base = match region {
            Region::Feishu => &self.feishu,
            Region::Lark => &self.lark,
        };
        call(&Request {
            method: "POST",
            url: format!("{base}/oauth/v1/app/registration"),
            headers: vec![(
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            )],
            body: Some(form(values)),
            seconds: Some(15),
            resolve: None,
        })
    }

    /// Start a login for an app called `name`.
    pub fn begin(&self, region: Region, name: &str) -> Result<Registration, Error> {
        let users = match region {
            Region::Lark => "open_id tenant_brand",
            Region::Feishu => "open_id",
        };
        // A code always comes from Feishu's server, as in Lark's own tools.
        let (status, answer) = self.post(
            Region::Feishu,
            &[
                ("action", "begin"),
                ("archetype", "PersonalAgent"),
                ("auth_method", "client_secret"),
                ("request_user_info", users),
            ],
        )?;
        let address = answer["verification_uri_complete"]
            .as_str()
            .or_else(|| answer["verification_uri"].as_str());
        let (Some(device), Some(address)) = (answer["device_code"].as_str(), address) else {
            return Err(refusal(status, &answer));
        };
        let code = answer["user_code"]
            .as_str()
            .filter(|_| answer["verification_uri_complete"].is_null());
        let seconds = answer["expires_in"]
            .as_u64()
            .or_else(|| answer["expire_in"].as_u64())
            .unwrap_or(600);
        Ok(Registration {
            device: device.to_owned(),
            url: registration_url(address, region, name, code),
            interval: Duration::from_secs(answer["interval"].as_u64().unwrap_or(5).max(1)),
            until: Instant::now() + Duration::from_secs(seconds),
            region,
            ask: Region::Feishu,
        })
    }

    /// Whether the person has finished the login.
    pub fn poll(&self, registration: &Registration) -> Result<Polled, Error> {
        if Instant::now() >= registration.until {
            return Ok(Polled::Expired);
        }
        let values = [("action", "poll"), ("device_code", &registration.device)];
        let (status, answer) = self.post(registration.ask, &values)?;
        Ok(polled(registration, status, &answer))
    }
}

/// The page of the code, with the name, the permissions and the events of the app that is made there.
fn registration_url(address: &str, region: Region, name: &str, code: Option<&str>) -> String {
    let address = match (region, address.split_once("://")) {
        (Region::Lark, Some((_, rest))) => {
            let path = rest.find('/').map_or("", |at| &rest[at..]);
            format!("{}{path}", Region::Lark.open_api())
        }
        _ => address.to_owned(),
    };
    let addons = json!({
        "preset": false,
        "scopes": {"tenant": SCOPES},
        "events": {"items": {"tenant": [
            "im.message.receive_v1",
            "im.chat.member.bot.added_v1",
            "im.chat.member.bot.deleted_v1",
        ]}},
        "callbacks": {"items": ["card.action.trigger"]},
    });
    let description = format!("Ask {name} from Feishu or Lark.");
    let addons = packed(addons.to_string().as_bytes());
    let mut values = Vec::new();
    if let Some(code) = code {
        values.push(("user_code", code));
    }
    values.extend([
        ("from", "sdk"),
        ("source", "node-sdk/orcxide"),
        ("tp", "sdk"),
        ("name", name),
        ("desc", &description),
        ("addons", &addons),
        ("createOnly", "true"),
    ]);
    let joint = if address.contains('?') { '&' } else { '?' };
    format!("{address}{joint}{}", form(&values))
}

/// Gzip, then base64 as addresses take it, as Lark's own tools pack it.
fn packed(bytes: &[u8]) -> String {
    use base64::Engine as _;
    use std::io::Write as _;

    let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to memory does not fail.
    let _ = packer.write_all(bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(packer.finish().unwrap_or_default())
}

fn polled(registration: &Registration, status: u16, answer: &Value) -> Polled {
    let error = answer["error"].as_str();
    match error {
        Some("expired_token") => return Polled::Expired,
        Some("access_denied") => return Polled::Denied,
        _ => {}
    }
    let waiting = matches!(error, Some("authorization_pending" | "slow_down"));
    let code = answer["code"].as_i64().unwrap_or_default();
    if !waiting && (error.is_some() || status >= 400 || code != 0) {
        let why = answer["error_description"].as_str().or(error);
        return Polled::Failed(why.unwrap_or("registration failed").to_owned());
    }
    let user = &answer["user_info"];
    let brand = user["tenant_brand"]
        .as_str()
        .map(str::to_ascii_lowercase)
        .filter(|brand| brand == "feishu" || brand == "lark")
        .map(|brand| Region::of(&brand));
    if brand == Some(Region::Lark) && registration.ask == Region::Feishu {
        return Polled::OnLark;
    }
    match (
        answer["client_id"].as_str(),
        answer["client_secret"].as_str(),
    ) {
        (Some(app), Some(secret)) if !waiting => {
            let region = brand.unwrap_or(registration.region);
            // The secret goes to the server of this region next, so it has to be the one that answered.
            if region != registration.ask {
                return Polled::Failed("the region of the app is not clear".to_owned());
            }
            Polled::Done {
                app: app.to_owned(),
                secret: secret.to_owned(),
                region,
                owner: user["open_id"].as_str().map(|id| Person {
                    id: id.to_owned(),
                    name: user["name"].as_str().unwrap_or("Someone").to_owned(),
                    username: None,
                }),
            }
        }
        _ => Polled::Pending,
    }
}

/// A frame of the long connection, `pbbp2.Frame` of Feishu's protocol.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub seq: u64,
    pub log: u64,
    pub service: u64,
    pub method: u64,
    pub headers: Vec<(String, String)>,
    /// The fields 6, 7 and 9, which are sent back as they came.
    pub others: Vec<(u64, Vec<u8>)>,
    pub payload: Vec<u8>,
}

/// A control frame, such as a ping.
const CONTROL: u64 = 0;
const DATA: u64 = 1;

fn put_number(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(u8::try_from(value & 0x7f).unwrap_or_default() | 0x80);
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap_or_default());
}

fn put_bytes(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
    put_number(out, field << 3 | 2);
    put_number(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn number(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn take<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = usize::try_from(number(bytes)?).ok()?;
    let (taken, rest) = bytes.split_at_checked(length)?;
    *bytes = rest;
    Some(taken)
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (field, value) in [self.seq, self.log, self.service, self.method]
            .into_iter()
            .enumerate()
        {
            put_number(&mut out, (field as u64 + 1) << 3);
            put_number(&mut out, value);
        }
        for (key, value) in &self.headers {
            let mut header = Vec::new();
            put_bytes(&mut header, 1, key.as_bytes());
            put_bytes(&mut header, 2, value.as_bytes());
            put_bytes(&mut out, 5, &header);
        }
        for (field, value) in &self.others {
            put_bytes(&mut out, *field, value);
        }
        if !self.payload.is_empty() {
            put_bytes(&mut out, 8, &self.payload);
        }
        out
    }

    pub fn decode(mut bytes: &[u8]) -> Option<Self> {
        let mut frame = Self::default();
        while !bytes.is_empty() {
            let tag = number(&mut bytes)?;
            match (tag >> 3, tag & 7) {
                (1, 0) => frame.seq = number(&mut bytes)?,
                (2, 0) => frame.log = number(&mut bytes)?,
                (3, 0) => frame.service = number(&mut bytes)?,
                (4, 0) => frame.method = number(&mut bytes)?,
                (5, 2) => {
                    let mut header = take(&mut bytes)?;
                    let (mut key, mut value) = (String::new(), String::new());
                    while !header.is_empty() {
                        let field = number(&mut header)? >> 3;
                        let text = String::from_utf8_lossy(take(&mut header)?).into_owned();
                        if field == 1 {
                            key = text;
                        } else {
                            value = text;
                        }
                    }
                    frame.headers.push((key, value));
                }
                (8, 2) => frame.payload = take(&mut bytes)?.to_vec(),
                (field, 2) => frame.others.push((field, take(&mut bytes)?.to_vec())),
                (_, 0) => {
                    number(&mut bytes)?;
                }
                _ => return None,
            }
        }
        Some(frame)
    }

    pub fn header(&self, key: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(name, _)| name == key);
        found.map(|(_, value)| value.as_str())
    }
}

/// The pieces of events that came in several frames.
#[derive(Debug, Default)]
pub struct Pieces(HashMap<String, Vec<Option<Vec<u8>>>>);

impl Pieces {
    /// The whole event of `frame`, once every piece of it is here.
    fn add(&mut self, frame: &Frame) -> Option<Vec<u8>> {
        let count = |key| frame.header(key).and_then(|n| n.parse::<usize>().ok());
        let sum = count("sum").unwrap_or(1);
        if sum <= 1 {
            return Some(frame.payload.clone());
        }
        let (id, at) = (frame.header("message_id")?, count("seq")?);
        if sum > 1024 || at >= sum {
            return None;
        }
        // What never got whole is not kept without end.
        if self.0.len() >= 64 && !self.0.contains_key(id) {
            self.0.clear();
        }
        let pieces = self
            .0
            .entry(id.to_owned())
            .or_insert_with(|| vec![None; sum]);
        if pieces.len() != sum {
            return None;
        }
        pieces[at] = Some(frame.payload.clone());
        if pieces.iter().any(Option::is_none) {
            return None;
        }
        self.0
            .remove(id)
            .map(|pieces| pieces.into_iter().flatten().flatten().collect())
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn read_for(socket: &Socket, time: Duration) -> io::Result<()> {
    let stream = match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => stream.get_ref(),
        _ => return Err(io::Error::other("an unknown kind of connection")),
    };
    stream.set_read_timeout(Some(time))
}

/// Open the long connection of `endpoint` and give each event to `event` until the connection ends or `stays` says
/// no. Each is acknowledged before it is given.
pub fn listen(
    endpoint: &Endpoint,
    mut stays: impl FnMut() -> bool,
    mut event: impl FnMut(Value),
) -> Result<(), String> {
    let failed = |error: tungstenite::Error| format!("the connection of Feishu/Lark: {error}");
    let (mut socket, _) = tungstenite::connect(&endpoint.url)
        // What it says may hold the address, which carries a ticket.
        .map_err(|_| "the connection of Feishu/Lark could not be opened".to_owned())?;
    read_for(&socket, Duration::from_secs(1)).map_err(|error| error.to_string())?;
    let ping = Frame {
        service: endpoint.service,
        method: CONTROL,
        headers: vec![("type".to_owned(), "ping".to_owned())],
        ..Frame::default()
    };
    let mut pinged = None::<Instant>;
    let mut heard = Instant::now();
    let mut pieces = Pieces::default();
    while stays() {
        if pinged.is_none_or(|at| at.elapsed() >= endpoint.ping) {
            socket
                .send(Message::Binary(ping.encode().into()))
                .map_err(failed)?;
            pinged = Some(Instant::now());
        }
        // Three pings without a word back mean that the line is dead.
        if heard.elapsed() > endpoint.ping * 3 {
            return Err("the connection of Feishu/Lark stopped answering".to_owned());
        }
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(error) => return Err(failed(error)),
        };
        heard = Instant::now();
        let Message::Binary(bytes) = message else {
            continue;
        };
        let Some(frame) = Frame::decode(&bytes) else {
            continue;
        };
        if frame.method != DATA || frame.header("type") != Some("event") {
            continue;
        }
        let Some(payload) = pieces.add(&frame) else {
            continue;
        };
        let mut ack = frame.clone();
        ack.headers.push(("biz_rt".to_owned(), "0".to_owned()));
        ack.payload = br#"{"code":200}"#.to_vec();
        socket
            .send(Message::Binary(ack.encode().into()))
            .map_err(failed)?;
        if let Ok(value) = serde_json::from_slice(&payload) {
            event(value);
        }
    }
    let _ = socket.close(None);
    Ok(())
}

/// A card of what an agent asks with the buttons of `choices`, or a grey one without that tells how it ended.
fn prompt_card(
    title: &str,
    body: &str,
    choices: Option<(u64, &[String])>,
    approval: bool,
) -> Value {
    let plain = |text: &str, most: usize| json!({"tag": "plain_text", "content": text.chars().take(most).collect::<String>()});
    let mut elements = Vec::new();
    if !body.is_empty() {
        elements.push(json!({"tag": "div", "text": plain(body, 8000)}));
    }
    let mut colour = "grey";
    if let Some((number, labels)) = choices {
        colour = if approval { "orange" } else { "blue" };
        for (index, label) in labels.iter().enumerate() {
            let kind = if approval && index == 0 {
                "primary"
            } else {
                "default"
            };
            elements.push(json!({
                "tag": "button",
                "type": kind,
                "text": plain(label, 64),
                "behaviors": [{"type": "callback", "value": {"p": number, "i": index}}],
            }));
        }
    }
    json!({"schema": "2.0", "config": {"update_multi": true},
        "header": {"template": colour, "title": plain(title, 200)},
        "body": {"elements": elements}})
}

/// A button of a card that was pressed.
#[derive(Debug, PartialEq, Eq)]
pub struct Tapped {
    pub number: u64,
    pub index: usize,
    pub person: String,
    pub chat: String,
}

/// The press of a button that `event` tells of.
pub fn tapped(event: &Value) -> Option<Tapped> {
    if event["header"]["event_type"] != json!("card.action.trigger") {
        return None;
    }
    let told = &event["event"];
    let value = &told["action"]["value"];
    Some(Tapped {
        number: value["p"].as_u64()?,
        index: usize::try_from(value["i"].as_u64()?).ok()?,
        person: told["operator"]["open_id"].as_str()?.to_owned(),
        chat: told["context"]["open_chat_id"].as_str()?.to_owned(),
    })
}

/// The words of a message of type text or post.
fn words(kind: &str, content: &Value) -> String {
    match kind {
        "text" => content["text"].as_str().unwrap_or_default().to_owned(),
        "post" => {
            let title = content["title"].as_str().unwrap_or_default();
            let rows = content["content"].as_array().into_iter().flatten();
            let rows = rows.map(|row| {
                let nodes = row.as_array().into_iter().flatten();
                nodes
                    .filter_map(|node| match node["tag"].as_str()? {
                        "at" => node["user_id"].as_str().map(str::to_owned),
                        "a" => Some(format!(
                            "{} ({})",
                            node["text"].as_str().unwrap_or_default(),
                            node["href"].as_str().unwrap_or_default()
                        )),
                        _ => node["text"].as_str().map(str::to_owned),
                    })
                    .collect::<String>()
            });
            std::iter::once(title.to_owned())
                .chain(rows)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => String::new(),
    }
}

/// The files that a message of the type `kind` holds.
fn attachments(kind: &str, content: &Value) -> Vec<Attachment> {
    let nodes: Vec<(&str, &Value)> = if kind == "post" {
        let rows = content["content"].as_array().into_iter().flatten();
        rows.flat_map(|row| row.as_array().into_iter().flatten())
            .map(|node| (node["tag"].as_str().unwrap_or_default(), node))
            .collect()
    } else {
        vec![(kind, content)]
    };
    nodes
        .into_iter()
        .filter_map(|(kind, node)| {
            let (key, name, mime, picture) = match kind {
                "image" | "img" => ("image_key", "image", "", true),
                "file" => ("file_key", "file", "", false),
                "audio" => ("file_key", "audio.opus", "audio/ogg", false),
                "media" => ("file_key", "video.mp4", "video/mp4", false),
                _ => return None,
            };
            let given = node["file_name"].as_str().filter(|n| !n.is_empty());
            Some(Attachment {
                key: node[key].as_str()?.to_owned(),
                name: given.unwrap_or(name).to_owned(),
                mime: mime.to_owned(),
                size: None,
                picture,
            })
        })
        .collect()
}

/// The message of `event` to the bot `open_id` of the app `app`, when it is one that orcxide reads.
pub fn incoming(app: &str, open_id: &str, event: &Value) -> Option<Incoming> {
    if event["header"]["event_type"] != json!("im.message.receive_v1") {
        return None;
    }
    let (message, sender) = (&event["event"]["message"], &event["event"]["sender"]);
    let id = message["message_id"].as_str()?;
    let chat = message["chat_id"].as_str()?;
    let group = message["chat_type"]
        .as_str()
        .is_some_and(|kind| kind != "p2p");
    let kind = message["message_type"].as_str().unwrap_or("text");
    let content = message["content"]
        .as_str()
        .and_then(|content| serde_json::from_str(content).ok())
        .unwrap_or_default();
    let mut text = words(kind, &content);
    let mut mentioned = false;
    let mut others = Vec::new();
    for mention in message["mentions"].as_array().into_iter().flatten() {
        let Some(key) = mention["key"].as_str() else {
            continue;
        };
        if mention["id"]["open_id"].as_str() == Some(open_id) {
            mentioned = true;
            text = text.replace(key, "");
        } else {
            others.push((
                key.to_owned(),
                mention["name"].as_str().unwrap_or("someone"),
            ));
        }
    }
    let to_other = others
        .iter()
        .any(|(key, _)| text.trim_start().starts_with(key));
    // The longest key first: `@_user_1` also begins `@_user_10`.
    others.sort_by_key(|(key, _)| std::cmp::Reverse(key.len()));
    for (key, name) in others {
        text = text.replace(&key, &format!("@{name}"));
    }
    let text = text.trim().to_owned();
    let files = attachments(kind, &content);
    if text.is_empty() && files.is_empty() {
        return None;
    }
    let topic = message["thread_id"].as_str().filter(|_| group);
    let conversation = match topic {
        Some(topic) => format!("lark:{app}:{chat}:topic:{topic}"),
        None if group => format!("lark:{app}:{chat}:chain:{id}"),
        None => format!("lark:{app}:{chat}:dm"),
    };
    let author = sender["sender_id"]["open_id"].as_str().unwrap_or_default();
    Some(Incoming {
        id: id.to_owned(),
        answers: message["parent_id"]
            .as_str()
            .filter(|_| group)
            .map(str::to_owned),
        conversation,
        target: Target {
            chat: chat.to_owned(),
            thread: topic.map(|_| 0),
            reply: group.then(|| id.to_owned()),
        },
        // Events say only which message is replied to.
        quoted: None,
        author: Person {
            id: author.to_owned(),
            // Events say no name.
            name: format!(
                "Feishu/Lark user {}",
                &author[author.len().saturating_sub(4)..]
            ),
            username: None,
        },
        from_program: sender["sender_type"]
            .as_str()
            .is_some_and(|kind| kind != "user"),
        text,
        place: match () {
            () if !group => Place::Direct,
            () if mentioned => Place::Named,
            () if to_other => Place::ToOther,
            () => Place::Unnamed,
        },
        sent_at: message["create_time"]
            .as_str()
            .and_then(|time| time.parse::<i64>().ok())
            .map_or(0, |milliseconds| milliseconds / 1000),
        files,
        note: None,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const APP: &str = "cli_0123456789abcdef";

    pub fn event(chat: &str, text: &str, mentions: &Value) -> Value {
        json!({
            "header": {"event_type": "im.message.receive_v1"},
            "event": {
                "sender": {"sender_id": {"open_id": "ou_ann1234"}, "sender_type": "user"},
                "message": {
                    "message_id": "om_1", "chat_id": "oc_1", "chat_type": chat,
                    "message_type": "text", "create_time": "100000",
                    "content": json!({"text": text}).to_string(), "mentions": mentions,
                },
            },
        })
    }

    #[test]
    fn the_files_of_a_message_and_of_a_post_are_read() {
        let mut sent = event("p2p", "", &json!([]));
        let message = &mut sent["event"]["message"];
        message["message_type"] = json!("file");
        message["content"] = json!(r#"{"file_key":"file_1","file_name":"a.pdf"}"#);
        let read = incoming(APP, "ou_bot", &sent).expect("read");
        assert_eq!(
            (read.text.as_str(), read.files[0].name.as_str()),
            ("", "a.pdf")
        );
        let post = json!({"title": "t", "content": [[{"tag": "img", "image_key": "img_1"}]]});
        sent["event"]["message"]["message_type"] = json!("post");
        sent["event"]["message"]["content"] = json!(post.to_string());
        let read = incoming(APP, "ou_bot", &sent).expect("read");
        assert_eq!(read.files[0].key, "img_1");
        assert!(read.files[0].picture);
    }

    #[test]
    fn a_message_that_is_picked_up_bears_a_reaction_until_it_is_answered() {
        let token = r#"{"code":0,"tenant_access_token":"t","expire":7200}"#;
        let added = r#"{"code":0,"data":{"reaction_id":"r_1"}}"#;
        let answers = [token, added, r#"{"code":0}"#].map(str::to_owned).to_vec();
        let (base, asked) = crate::chat_apps::tests::stand_server(answers);
        let api = Api::at(&base, "cli_pickup", "secret");
        api.pickup("om_1", true).expect("added");
        api.pickup("om_1", false).expect("removed");
        // There is nothing more to take away.
        api.pickup("om_1", false).expect("nothing");
        let asked = asked.join().expect("asked");
        assert!(asked[1].starts_with("POST /open-apis/im/v1/messages/om_1/reactions "));
        assert!(asked[1].contains(r#""emoji_type":"OnIt""#));
        assert!(asked[2].starts_with("DELETE /open-apis/im/v1/messages/om_1/reactions/r_1 "));
    }

    #[test]
    fn people_are_named_from_the_members_of_the_chat() {
        let token = r#"{"code":0,"tenant_access_token":"t","expire":7200}"#;
        let first = r#"{"code":0,"data":{"users":[{"member_id":"ou_a","name":"Ann"}],"has_more":true,"page_token":"p2"}}"#;
        let second = r#"{"code":0,"data":{"bots":[{"member_id":"ou_b","name":"Helper"}]}}"#;
        let answers = [token, first, second].map(str::to_owned).to_vec();
        let (base, asked) = crate::chat_apps::tests::stand_server(answers);
        let api = Api::at(&base, APP, "secret");
        assert_eq!(api.member_name("oc_1", "ou_b").as_deref(), Some("Helper"));
        // Kept: nothing more is asked, also not for someone who is not there.
        assert_eq!(api.member_name("oc_1", "ou_a").as_deref(), Some("Ann"));
        assert_eq!(api.member_name("oc_1", "ou_none"), None);
        let asked = asked.join().expect("server");
        assert!(
            asked[1].starts_with(
                "GET /open-apis/im/v1/chats/oc_1/members/list?member_id_type=open_id&page_size=100 "
            ),
            "{asked:?}"
        );
        assert!(asked[2].contains("&page_token=p2 "), "{asked:?}");
    }

    #[test]
    fn a_resource_of_a_message_is_fetched_with_the_access_token() {
        let token = r#"{"code":0,"tenant_access_token":"t","expire":7200}"#;
        let (base, asked) =
            crate::chat_apps::tests::stand_server(vec![token.to_owned(), "bytes".to_owned()]);
        let file = Attachment {
            key: "img_1".to_owned(),
            picture: true,
            ..Attachment::default()
        };
        let api = Api::at(&base, APP, "secret");
        assert_eq!(api.download("om_1", &file, 10), Ok(b"bytes".to_vec()));
        let asked = asked.join().expect("server");
        let path = "GET /open-apis/im/v1/messages/om_1/resources/img_1?type=image ";
        assert!(asked[1].starts_with(path), "{asked:?}");
        assert!(asked[1].contains("Bearer t"), "{asked:?}");
    }

    #[test]
    fn a_direct_message_and_a_mention_in_a_group_are_read() {
        let read = incoming(APP, "ou_bot", &event("p2p", " hi ", &json!([]))).expect("read");
        assert_eq!(read.conversation, format!("lark:{APP}:oc_1:dm"));
        assert_eq!((read.text.as_str(), read.sent_at), ("hi", 100));
        let mentions = json!([
            {"key": "@_user_1", "id": {"open_id": "ou_bot"}, "name": "Scout"},
            {"key": "@_user_2", "id": {"open_id": "ou_bo"}, "name": "Bo"},
        ]);
        let asked = event("group", "@_user_1 ask @_user_2", &mentions);
        let read = incoming(APP, "ou_bot", &asked).expect("read");
        assert_eq!(read.place, Place::Named);
        assert_eq!(read.text, "ask @Bo");
        assert_eq!(read.conversation, format!("lark:{APP}:oc_1:chain:om_1"));
        assert_eq!(incoming(APP, "ou_bot", &json!({})), None);
    }

    #[test]
    fn each_event_of_the_connection_is_acknowledged_and_given_once() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let at = server.local_addr().expect("address");
        let answering = std::thread::spawn(move || {
            let (stream, _) = server.accept().expect("accepted");
            let mut socket = tungstenite::accept(stream).expect("handshake");
            let ping = Frame::decode(&socket.read().expect("ping").into_data()).expect("frame");
            let frame = Frame {
                service: 7,
                method: DATA,
                headers: vec![("type".to_owned(), "event".to_owned())],
                payload: br#"{"n":1}"#.to_vec(),
                ..Frame::default()
            };
            socket
                .send(Message::Binary(frame.encode().into()))
                .expect("sent");
            let ack = Frame::decode(&socket.read().expect("ack").into_data()).expect("frame");
            (ping, ack)
        });
        let endpoint = Endpoint {
            url: format!("ws://{at}/ws"),
            service: 7,
            ping: Duration::from_secs(60),
        };
        let events = std::cell::RefCell::new(Vec::new());
        listen(
            &endpoint,
            || events.borrow().is_empty(),
            |event| events.borrow_mut().push(event),
        )
        .expect("listened");
        let (ping, ack) = answering.join().expect("server");
        assert_eq!(ping.header("type"), Some("ping"));
        assert_eq!((ack.service, ack.payload), (7, br#"{"code":200}"#.to_vec()));
        assert_eq!(events.into_inner(), [json!({"n": 1})]);
    }

    #[test]
    fn a_frame_is_read_as_it_is_written_and_pieces_are_joined() {
        let frame = Frame {
            seq: 300,
            log: u64::MAX,
            service: 7,
            method: DATA,
            headers: vec![("type".to_owned(), "event".to_owned())],
            others: vec![(9, b"log".to_vec())],
            payload: b"{}".to_vec(),
        };
        assert_eq!(Frame::decode(&frame.encode()), Some(frame));
        assert_eq!(Frame::decode(&[0x0a, 0xff]), None);
        let piece = |at: &str, payload: &str| Frame {
            headers: [("message_id", "m"), ("sum", "2"), ("seq", at)]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .into(),
            payload: payload.into(),
            ..Frame::default()
        };
        let mut pieces = Pieces::default();
        assert_eq!(pieces.add(&piece("1", "cd")), None);
        assert_eq!(pieces.add(&piece("0", "ab")), Some(b"abcd".to_vec()));
    }

    #[test]
    fn the_login_asks_larks_server_once_the_person_is_on_lark() {
        let mut registration = Registration {
            device: "d".to_owned(),
            url: String::new(),
            interval: Duration::from_secs(5),
            until: Instant::now() + Duration::from_secs(60),
            region: Region::Lark,
            ask: Region::Feishu,
        };
        let on_lark = json!({"user_info": {"tenant_brand": "lark"}});
        assert_eq!(polled(&registration, 200, &on_lark), Polled::OnLark);
        let pending = json!({"error": "authorization_pending"});
        assert_eq!(polled(&registration, 400, &pending), Polled::Pending);
        registration.ask = Region::Lark;
        let done = json!({"client_id": APP, "client_secret": "s",
            "user_info": {"tenant_brand": "lark", "open_id": "ou_1", "name": "Ann"}});
        assert!(matches!(
            polled(&registration, 200, &done),
            Polled::Done {
                region: Region::Lark,
                owner: Some(_),
                ..
            }
        ));
        let url = registration_url("https://open.feishu.cn/page", Region::Lark, "Scout", None);
        assert!(
            url.starts_with("https://open.larksuite.com/page?from=sdk&"),
            "{url}"
        );
        assert!(
            url.contains("&name=Scout&") && url.contains("&addons=H4sI"),
            "{url}"
        );
    }
}
