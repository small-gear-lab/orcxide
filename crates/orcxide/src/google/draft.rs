// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-gmail-write.ts
//   src/main/google/google-gmail-draft-compose.ts
//   src/main/google/gmail-mime-message.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Writing mail: a draft is saved first and sent as its own step. A reply stays in its thread, a revised draft keeps
//! what it is not given, and nothing is ever deleted: a draft goes to Trash.

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::api::{Api, Body};
use super::mail::{self, Message, Ref, Thread, body_text, parse_ref, read};
use super::scopes::Service;
use super::text;

/// The most of the files of a forward, in bytes.
const FORWARD_MAX: u64 = 2_900_000;
/// The most that `--attach` takes in all, in bytes: what Orca's request to a host leaves room for.
pub const ATTACH_MAX: u64 = 562_080;

#[derive(Debug, Default, Clone)]
pub struct File {
    pub name: String,
    pub kind: Option<String>,
    pub data: Vec<u8>,
}

/// What `gmail draft` was given.
#[derive(Debug, Default)]
pub struct Given {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
    pub reply_to: Option<String>,
    pub reply_all: bool,
    pub forward: Option<String>,
    pub draft: Option<String>,
    pub attachments: Vec<File>,
}

impl Given {
    const fn nobody(&self) -> bool {
        self.to.is_empty() && self.cc.is_empty() && self.bcc.is_empty()
    }
}

#[derive(Debug, Default)]
struct Mime {
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    subject: String,
    body: String,
    in_reply_to: Option<String>,
    references: Option<String>,
    attachments: Vec<File>,
}

/// A header value with no line breaks: someone else's subject must not add headers.
fn one_line(value: &str) -> String {
    let parts: Vec<&str> = value
        .split(['\r', '\n'])
        .filter(|p| !p.is_empty())
        .collect();
    parts.join(" ").trim().to_owned()
}

fn printable(text: &str) -> bool {
    text.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// The encoded words of RFC 2047, each under the limit, split between characters.
fn header_text(value: &str) -> String {
    let value = one_line(value);
    if printable(&value) {
        return value;
    }
    let mut words = vec![String::new()];
    for c in value.chars() {
        if words.last().is_some_and(|w| w.len() + c.len_utf8() > 45) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
    }
    let words: Vec<String> = words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", STANDARD.encode(w)))
        .collect();
    words.join(" ")
}

fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// `Sam Lee <sam@x.com>` or `sam@x.com` as one address of a header.
fn address(entry: &str) -> Result<String, String> {
    let entry = one_line(entry);
    let clean = if entry.ends_with('>') {
        entry.clone()
    } else {
        text::without_comments(&entry).trim().to_owned()
    };
    let named = clean
        .strip_suffix('>')
        .and_then(|rest| rest.rsplit_once('<'))
        .filter(|(before, inside)| !before.contains(['<', '>']) && !inside.contains('>'));
    let (name, email) = named.map_or(("", clean.as_str()), |(name, email)| (name, email));
    let email = email.trim();
    if !text::plausible(email) {
        return Err(format!(
            "\"{}\" isn't an email address. `orcxide contacts find <name>` looks one up.",
            text::clip(&entry, 80)
        ));
    }
    let mut name = name.trim().to_owned();
    if name.len() >= 2 && name.starts_with('"') && name.ends_with('"') {
        let mut characters = name[1..name.len() - 1].chars();
        let mut plain = String::new();
        while let Some(c) = characters.next() {
            plain.extend(if c == '\\' {
                characters.next()
            } else {
                Some(c)
            });
        }
        name = plain;
    }
    Ok(if name.is_empty() {
        email.to_owned()
    } else if printable(&name) {
        format!("\"{}\" <{email}>", escaped(&name))
    } else {
        format!("{} <{email}>", header_text(&name))
    })
}

/// The bare address of an entry, in lower case, to compare who is who.
fn address_of(entry: &str) -> String {
    text::mailbox(entry).unwrap_or_else(|| entry.trim().to_lowercase())
}

fn base64_lines(data: &[u8]) -> String {
    let all = STANDARD.encode(data);
    let lines: Vec<&str> = all
        .as_bytes()
        .chunks(76)
        .filter_map(|line| std::str::from_utf8(line).ok())
        .collect();
    lines.join("\r\n")
}

/// The octets of an extended value of RFC 2231.
fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Up to 60 bytes a segment, never cut inside an escape or inside a character.
fn segments(encoded: &str) -> Vec<&str> {
    let bytes = encoded.as_bytes();
    let continued = |at: usize| {
        bytes.get(at) == Some(&b'%') && bytes.get(at + 1).is_some_and(|b| b"89AB".contains(b))
    };
    let mut found = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + 60).min(bytes.len());
        if bytes[end - 1] == b'%' {
            end -= 1;
        } else if end >= 2 && bytes[end - 2] == b'%' {
            end -= 2;
        }
        while continued(end) {
            end -= 3;
        }
        found.push(&encoded[start..end]);
        start = end;
    }
    found
}

fn disposition(name: &str) -> String {
    let clean = one_line(name).replace(['\\', '/'], "_");
    let encoded = format!("UTF-8''{}", percent(&clean));
    let value = if printable(&clean) {
        format!("filename=\"{}\"", escaped(&clean))
    } else {
        format!("filename*={encoded}")
    };
    let single = format!("Content-Disposition: attachment; {value}");
    if single.len() <= 998 {
        return single;
    }
    let mut lines = vec!["Content-Disposition: attachment".to_owned()];
    for (index, segment) in segments(&encoded).into_iter().enumerate() {
        lines.push(format!("filename*{index}*={segment}"));
    }
    lines.join(";\r\n ")
}

fn kind_of(file: &File) -> &str {
    if let Some(kind) = &file.kind {
        return kind;
    }
    let ending = file
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    match ending.as_deref() {
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Fold at the space that is there, never inside a word; one wider than a line folds only at the hard limit.
fn fold(header: &str) -> String {
    let mut result = String::new();
    let mut width = 0;
    let mut rest = header;
    while !rest.is_empty() {
        let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let word = rest[spaces..]
            .find([' ', '\t'])
            .map_or(rest.len(), |at| at + spaces);
        let (part, after) = rest.split_at(word);
        rest = after;
        let size = part.len();
        if width + size > if size <= 76 { 76 } else { 998 } && !part.trim().is_empty() {
            result.push_str("\r\n");
            width = 0;
        }
        result.push_str(part);
        width += size;
    }
    result
}

/// The RFC 5322 message of a draft. Gmail fills in From and Date.
fn message(mail: &Mime, boundary: &str) -> Result<String, String> {
    let mut headers = Vec::new();
    for (name, list) in [("To", &mail.to), ("Cc", &mail.cc), ("Bcc", &mail.bcc)] {
        if !list.is_empty() {
            let each = list
                .iter()
                .map(|one| address(one))
                .collect::<Result<Vec<_>, _>>()?;
            headers.push(format!("{name}: {}", each.join(", ")));
        }
    }
    headers.push(format!("Subject: {}", header_text(&mail.subject)));
    if let Some(id) = &mail.in_reply_to {
        headers.push(format!("In-Reply-To: {}", one_line(id)));
    }
    if let Some(ids) = &mail.references {
        headers.push(format!("References: {}", one_line(ids)));
    }
    headers.push("MIME-Version: 1.0".to_owned());
    let mut lines: Vec<String> = headers.iter().map(|header| fold(header)).collect();
    let body = mail.body.replace("\r\n", "\n").replace('\n', "\r\n");
    let text = [
        "Content-Type: text/plain; charset=\"UTF-8\"".to_owned(),
        "Content-Transfer-Encoding: base64".to_owned(),
        String::new(),
        base64_lines(body.as_bytes()),
    ];
    if mail.attachments.is_empty() {
        lines.extend(text);
        return Ok(lines.join("\r\n"));
    }
    lines.push(format!(
        "Content-Type: multipart/mixed; boundary=\"{boundary}\""
    ));
    lines.push(String::new());
    lines.push(format!("--{boundary}"));
    lines.extend(text);
    for file in &mail.attachments {
        lines.push(format!("--{boundary}"));
        lines.push(format!("Content-Type: {}", one_line(kind_of(file))));
        lines.push(disposition(&file.name));
        lines.push("Content-Transfer-Encoding: base64".to_owned());
        lines.push(String::new());
        lines.push(base64_lines(&file.data));
    }
    lines.push(format!("--{boundary}--"));
    lines.push(String::new());
    Ok(lines.join("\r\n"))
}

fn header_list(message: &Message, name: &str) -> Vec<String> {
    message.header(name).map_or_default(text::split)
}

/// The message that a reply or forward is about: the one named, or a thread's latest.
fn original(api: &Api, given: &str) -> Result<Message, String> {
    let target = parse_ref(given)?;
    let at = mail::url(api, &target.path(), &[("format", "full")])?;
    let found = api.get(Service::Gmail, &at)?;
    if !target.thread {
        return read(found);
    }
    let thread: Thread = read(found)?;
    let latest = thread
        .messages
        .into_iter()
        .rev()
        .find(|m| !m.labelled("DRAFT"));
    latest.ok_or_else(|| "That thread has no message to answer.".to_owned())
}

fn quoted(message: &Message, said: &str) -> String {
    let when = message.header("Date").unwrap_or_default();
    let who = message.header("From").unwrap_or_default();
    let mut lines = vec![format!("On {when}, {who} wrote:")];
    lines.extend(said.split('\n').map(|line| {
        if line.is_empty() {
            ">".to_owned()
        } else {
            format!("> {line}")
        }
    }));
    lines.join("\n")
}

fn forwarded(message: &Message, body: &str) -> String {
    let header = |name: &str| message.header(name).unwrap_or_default();
    let mut lines = vec![
        "---------- Forwarded message ---------".to_owned(),
        format!("From: {}", header("From")),
        format!("Date: {}", header("Date")),
        format!("Subject: {}", header("Subject")),
        format!("To: {}", header("To")),
    ];
    if !header("Cc").is_empty() {
        lines.push(format!("Cc: {}", header("Cc")));
    }
    lines.push(String::new());
    lines.push(body.to_owned());
    lines.join("\n")
}

fn prefixed(prefixes: &[&str], add: &str, subject: &str) -> String {
    let lower = subject.to_lowercase();
    if prefixes.iter().any(|p| lower.starts_with(p)) {
        subject.to_owned()
    } else {
        format!("{add}{subject}")
    }
}

/// Recipients without repeats or the account itself, in the order given.
fn people(entries: Vec<String>, mut seen: HashSet<String>) -> Vec<String> {
    entries
        .into_iter()
        .filter(|entry| seen.insert(address_of(entry)))
        .collect()
}

/// The files of a message, to send on with it.
fn kept_files(api: &Api, message: &Message) -> Result<Vec<File>, String> {
    let files = mail::attachments(message);
    let total: u64 = files.iter().filter_map(|f| f.size).sum();
    if total > FORWARD_MAX {
        return Err("Its attachments are over 2.9 MB together; forward it from Gmail.".to_owned());
    }
    mail::at_once(&files, |file| {
        let (found, data) = mail::download(api, &file.id, FORWARD_MAX)?;
        Ok(File {
            name: found.name,
            kind: found.kind,
            data,
        })
    })
}

/// RFC 5322 3.6.4: the References of the parent, or else its In-Reply-To when that names one message, then its
/// Message-ID.
fn references(parent: &Message, id: Option<&str>) -> Option<String> {
    let in_reply_to: Vec<&str> = parent
        .header("In-Reply-To")
        .unwrap_or_default()
        .split_inclusive('>')
        .filter_map(|one| one.find('<').map(|at| &one[at..]))
        .filter(|one| one.ends_with('>'))
        .collect();
    let ancestry = parent
        .header("References")
        .filter(|said| !said.is_empty())
        .or_else(|| (in_reply_to.len() == 1).then(|| in_reply_to[0]));
    let all: Vec<&str> = [ancestry, id].into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join(" "))
}

struct Composed {
    mime: Mime,
    thread: Option<String>,
    kind: &'static str,
    answers_spam: bool,
}

fn reply(api: &Api, given: &Given, to_what: &str) -> Result<Composed, String> {
    let original = original(api, to_what)?;
    let me = api.email.to_lowercase();
    let sender = original
        .header("Reply-To")
        .or_else(|| original.header("From"))
        .unwrap_or_default();
    // Answering your own message goes back to the people it went to.
    let from = address_of(original.header("From").unwrap_or_default());
    let from_me = original.labelled("SENT") || from == me;
    // Drop the alias it was sent from only where the original gives recipients, not from --to and --cc.
    let without_sender = |entries: Vec<String>| -> Vec<String> {
        entries
            .into_iter()
            .filter(|entry| !from_me || address_of(entry) != from)
            .collect()
    };
    let mut to = without_sender(if from_me {
        header_list(&original, "To")
    } else {
        text::split(sender)
    });
    let mut everyone = Vec::new();
    if given.reply_all {
        if !from_me {
            everyone = header_list(&original, "To");
        }
        everyone.extend(header_list(&original, "Cc"));
        everyone = without_sender(everyone);
    }
    let subject = prefixed(
        &["re:"],
        "Re: ",
        original.header("Subject").unwrap_or_default(),
    );
    if given
        .subject
        .as_deref()
        .is_some_and(|s| s.trim() != subject)
    {
        return Err(format!(
            "A reply keeps the subject \"{subject}\" so it stays in its thread; drop --subject, or start a new draft without --reply-to."
        ));
    }
    to.extend(given.to.iter().cloned());
    let to = people(to, HashSet::from([me.clone()]));
    everyone.extend(given.cc.iter().cloned());
    let mut taken = HashSet::from([me]);
    taken.extend(to.iter().map(|one| address_of(one)));
    let id = original.header("Message-ID");
    let body = [
        given.body.clone().unwrap_or_default(),
        String::new(),
        quoted(&original, &body_text(api, &original, false)?),
    ]
    .join("\n");
    Ok(Composed {
        kind: "reply",
        answers_spam: original.labelled("SPAM"),
        thread: Some(original.thread_id.clone()),
        mime: Mime {
            to,
            cc: people(everyone, taken),
            bcc: given.bcc.clone(),
            subject,
            body,
            in_reply_to: id.map(str::to_owned),
            references: references(&original, id),
            attachments: Vec::new(),
        },
    })
}

fn forward(api: &Api, given: &Given, what: &str) -> Result<Composed, String> {
    if given.nobody() {
        return Err("Say who to forward it to with --to, --cc or --bcc.".to_owned());
    }
    let original = original(api, what)?;
    let subject = given.subject.clone().unwrap_or_else(|| {
        let was = original.header("Subject").unwrap_or_default();
        prefixed(&["fwd:", "fw:"], "Fwd: ", was)
    });
    let body = [
        given.body.clone().unwrap_or_default(),
        String::new(),
        forwarded(&original, &body_text(api, &original, false)?),
    ]
    .join("\n");
    Ok(Composed {
        kind: "forward",
        thread: None,
        answers_spam: false,
        mime: Mime {
            to: given.to.clone(),
            cc: given.cc.clone(),
            bcc: given.bcc.clone(),
            subject,
            body,
            in_reply_to: None,
            references: None,
            attachments: kept_files(api, &original)?,
        },
    })
}

/// A revision keeps the recipients, subject, thread, text and files of the draft unless it is given new ones.
fn revision(api: &Api, given: &Given, old: &Message) -> Result<Composed, String> {
    let or = |new: &[String], name: &str| {
        if new.is_empty() {
            header_list(old, name)
        } else {
            new.to_vec()
        }
    };
    let in_reply_to = old.header("In-Reply-To").map(str::to_owned);
    let body = match &given.body {
        Some(body) => body.clone(),
        None => body_text(api, old, true)?,
    };
    Ok(Composed {
        kind: if in_reply_to.is_some() {
            "reply"
        } else {
            "new"
        },
        thread: Some(old.thread_id.clone()),
        answers_spam: false,
        mime: Mime {
            to: or(&given.to, "To"),
            cc: or(&given.cc, "Cc"),
            bcc: or(&given.bcc, "Bcc"),
            subject: given
                .subject
                .clone()
                .unwrap_or_else(|| old.header("Subject").unwrap_or_default().to_owned()),
            body,
            in_reply_to,
            references: old.header("References").map(str::to_owned),
            attachments: kept_files(api, old)?,
        },
    })
}

fn new_mail(given: &Given) -> Result<Composed, String> {
    if given.nobody() {
        return Err("Say who it is to with --to, --cc or --bcc.".to_owned());
    }
    let subject = given.subject.clone().filter(|s| !s.trim().is_empty());
    let subject = subject.ok_or("Give it a --subject.")?;
    Ok(Composed {
        kind: "new",
        thread: None,
        answers_spam: false,
        mime: Mime {
            to: given.to.clone(),
            cc: given.cc.clone(),
            bcc: given.bcc.clone(),
            subject,
            body: given.body.clone().unwrap_or_default(),
            ..Mime::default()
        },
    })
}

/// `gmail:draft:<id>` as it is printed, or a bare id of a draft.
fn parse_draft(given: &str) -> Result<String, String> {
    let trimmed = given.trim();
    let id = trimmed.strip_prefix("gmail:draft:").unwrap_or(trimmed);
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if id.is_empty() || !id.chars().all(fine) {
        return Err(format!(
            "\"{}\" isn't a draft id. Use the gmail:draft:… ref `orcxide gmail draft` prints.",
            text::clip(trimmed, 80)
        ));
    }
    Ok(id.to_owned())
}

#[derive(Deserialize)]
struct Draft {
    id: String,
    message: Message,
}

fn read_draft(api: &Api, id: &str, format: &str) -> Result<Draft, String> {
    let at = mail::url(api, &format!("drafts/{id}"), &[("format", format)])?;
    let found = api.find(Service::Gmail, &at)?.ok_or_else(|| {
        format!(
            "{} has no such draft: it was sent (`orcxide gmail search \"in:sent\"` shows what went out) or deleted, or it is in another account (--account).",
            api.email
        )
    })?;
    read(found)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub account: String,
    #[serde(rename = "ref")]
    pub id: String,
    pub message_ref: String,
    pub thread_ref: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub kind: &'static str,
    pub updated: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub answers_spam: bool,
    pub attachments: Vec<String>,
    pub link: String,
}

/// Saves a new draft, or revises one with `--draft`; never sends.
pub fn save(api: &Api, given: Given) -> Result<Saved, String> {
    if given.reply_to.is_some() && given.forward.is_some() {
        return Err("Pick one: --reply-to answers a message, --forward passes it on.".to_owned());
    }
    if given.reply_all && given.reply_to.is_none() {
        return Err("--reply-all goes with --reply-to <message>.".to_owned());
    }
    let draft = given.draft.as_deref().map(parse_draft).transpose()?;
    if draft.is_some() && (given.reply_to.is_some() || given.forward.is_some()) {
        return Err("A draft keeps what it answers or forwards; pass --draft with only the changes. To answer another message, save a new draft; if you made this one, move it to Trash with `orcxide gmail trash-draft`.".to_owned());
    }
    let composed = if let Some(draft) = &draft {
        revision(api, &given, &read_draft(api, draft, "full")?.message)?
    } else if let Some(to_what) = &given.reply_to {
        reply(api, &given, to_what)?
    } else if let Some(what) = &given.forward {
        forward(api, &given, what)?
    } else {
        new_mail(&given)?
    };
    let Composed {
        mut mime,
        thread,
        kind,
        answers_spam,
    } = composed;
    mime.attachments.extend(given.attachments);
    let bytes: u64 = mime.attachments.iter().map(|f| f.data.len() as u64).sum();
    if bytes > FORWARD_MAX {
        return Err("Attachments come to more than a draft from orcxide takes, 2.9 MB. Share a Drive link instead.".to_owned());
    }
    let random = || crate::bot_tool_oauth::random().map_err(|error| error.to_string());
    let raw = message(&mime, &random()?)?;
    let mut said = json!({"message": {}});
    if let Some(thread) = &thread {
        said["message"]["threadId"] = json!(thread);
    }
    if let Some(draft) = &draft {
        said["id"] = json!(draft);
    }
    let boundary = format!("orcxide-{}", random()?);
    let upload = [
        format!("--{boundary}"),
        "Content-Type: application/json; charset=UTF-8".to_owned(),
        String::new(),
        said.to_string(),
        format!("--{boundary}"),
        "Content-Type: message/rfc822".to_owned(),
        String::new(),
        raw,
        format!("--{boundary}--"),
        String::new(),
    ]
    .join("\r\n");
    let at = draft.as_ref().map_or_default(|id| format!("/{id}"));
    let at = format!(
        "{}/drafts{at}?uploadType=multipart",
        api.host.ends.gmail_upload
    );
    let body = Body::Raw(
        format!("multipart/related; boundary={boundary}"),
        upload.into_bytes(),
    );
    let method = if draft.is_some() { "PUT" } else { "POST" };
    let saved: Draft = read(api.send(Service::Gmail, method, &at, &body, None)?)?;
    let link =
        url::Url::parse_with_params("https://mail.google.com/mail/", [("authuser", &api.email)])
            .map_err(|error| error.to_string())?;
    Ok(Saved {
        account: api.email.clone(),
        id: format!("gmail:draft:{}", saved.id),
        message_ref: format!("gmail:msg:{}", saved.message.id),
        thread_ref: format!("gmail:thread:{}", saved.message.thread_id),
        to: mime.to,
        cc: mime.cc,
        bcc: mime.bcc,
        subject: mime.subject,
        kind,
        updated: draft.is_some(),
        answers_spam,
        attachments: mime.attachments.into_iter().map(|f| f.name).collect(),
        // Gmail answers /mail/u/<email>/ with a 404; authuser picks the account in any browser.
        link: format!("{link}#drafts?compose={}", saved.message.id),
    })
}

/// The subject and people of a mail, as Google holds them.
#[derive(Debug, Serialize)]
pub struct Envelope {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
}

fn envelope(message: &Message) -> Envelope {
    Envelope {
        to: header_list(message, "To"),
        cc: header_list(message, "Cc"),
        bcc: header_list(message, "Bcc"),
        subject: message.header("Subject").unwrap_or_default().to_owned(),
    }
}

#[derive(Debug, Serialize)]
pub struct Trashed {
    pub account: String,
    #[serde(rename = "ref")]
    pub id: String,
    #[serde(flatten)]
    pub mail: Envelope,
}

/// Moves a draft to Trash, never deletes it.
pub fn trash(api: &Api, given: &str) -> Result<Trashed, String> {
    let id = parse_draft(given)?;
    // Every revision gives the draft a new message, so the one of now is looked up.
    let message = read_draft(api, &id, "metadata")?.message;
    let at = mail::url(api, &format!("messages/{}/trash", message.id), &[])?;
    api.send(Service::Gmail, "POST", &at, &Body::None, None)?;
    Ok(Trashed {
        account: api.email.clone(),
        id: format!("gmail:draft:{id}"),
        mail: envelope(&message),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub account: String,
    pub message_ref: String,
    pub thread_ref: String,
    #[serde(flatten)]
    pub mail: Envelope,
}

/// Sends a saved draft as it is.
pub fn send(api: &Api, given: &str) -> Result<Sent, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Answer {
        id: String,
        thread_id: String,
    }
    let id = parse_draft(given)?;
    let message = read_draft(api, &id, "metadata")?.message;
    if message.labelled("TRASH") {
        return Err(
            "That draft is in Trash, so it was not sent. Move to Inbox in Gmail brings it back."
                .to_owned(),
        );
    }
    let mail = envelope(&message);
    if mail.to.is_empty() && mail.cc.is_empty() && mail.bcc.is_empty() {
        return Err("That draft has no recipients. Add them with `orcxide gmail draft --draft <ref> --to …`.".to_owned());
    }
    let at = mail::url(api, "drafts/send", &[])?;
    let sent: Answer = read(api.send(
        Service::Gmail,
        "POST",
        &at,
        &Body::Json(json!({"id": id})),
        None,
    )?)?;
    Ok(Sent {
        account: api.email.clone(),
        message_ref: format!("gmail:msg:{}", sent.id),
        thread_ref: format!("gmail:thread:{}", sent.thread_id),
        mail,
    })
}

#[derive(Debug, Clone, Deserialize)]
struct Label {
    id: String,
    name: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

/// Gmail's own labels, by the names people use for them.
const SYSTEM: [(&str, &str); 4] = [
    ("inbox", "INBOX"),
    ("unread", "UNREAD"),
    ("starred", "STARRED"),
    ("important", "IMPORTANT"),
];

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn system(name: &str) -> Option<&'static str> {
    SYSTEM
        .iter()
        .find(|(n, _)| *n == key(name))
        .map(|(_, id)| *id)
}

/// The ids of labels by name, and the ones that were made for it.
fn label_ids(
    api: &Api,
    names: &[String],
    create: bool,
    existing: &mut Vec<Label>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let (mut ids, mut created) = (Vec::new(), Vec::new());
    for name in names {
        let name = name.trim();
        let found = system(name).map(str::to_owned).or_else(|| {
            let found = existing.iter().find(|l| {
                l.name.to_lowercase() == key(name) && l.kind.as_deref() != Some("system")
            });
            found.map(|l| l.id.clone())
        });
        if let Some(found) = found {
            ids.push(found);
            continue;
        }
        if !create {
            return Err(format!("There is no Gmail label \"{name}\"."));
        }
        let new = json!({"name": name, "labelListVisibility": "labelShow", "messageListVisibility": "show"});
        let at = mail::url(api, "labels", &[])?;
        let made: Label = read(api.send(Service::Gmail, "POST", &at, &Body::Json(new), None)?)?;
        ids.push(made.id.clone());
        created.push(made.name.clone());
        existing.push(made);
    }
    Ok((ids, created))
}

#[derive(Debug, Serialize)]
pub struct Modified {
    pub account: String,
    pub refs: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub created: Vec<String>,
}

/// Adds labels to threads or messages and takes them off: to archive is to take off Inbox.
pub fn modify(
    api: &Api,
    refs: &[&str],
    add: &[String],
    remove: &[String],
) -> Result<Modified, String> {
    #[derive(Deserialize)]
    struct Labels {
        #[serde(default)]
        labels: Vec<Label>,
    }
    if refs.is_empty() {
        return Err("Name the mail: gmail:thread:… or gmail:msg:… refs.".to_owned());
    }
    if add.is_empty() && remove.is_empty() {
        return Err("Say which labels to --add or --remove.".to_owned());
    }
    let targets = refs
        .iter()
        .map(|r| parse_ref(r))
        .collect::<Result<Vec<Ref>, _>>()?;
    let names: Vec<&String> = add.iter().chain(remove).collect();
    if remove.iter().any(|name| key(name) == "spam") {
        return Err(
            "To take mail out of Spam, use --add Inbox instead: it moves to the inbox.".to_owned(),
        );
    }
    if names
        .iter()
        .any(|name| ["trash", "spam"].contains(&key(name).as_str()))
    {
        return Err(
            "orcxide doesn't move mail to Spam, or in or out of Trash; archive it, or use Gmail."
                .to_owned(),
        );
    }
    let adding: HashSet<String> = add.iter().map(|name| key(name)).collect();
    if let Some(both) = remove.iter().find(|name| adding.contains(&key(name))) {
        return Err(format!(
            "\"{}\" is in both --add and --remove; pick one.",
            both.trim()
        ));
    }
    let mut existing = if names.iter().any(|name| system(name).is_none()) {
        let at = mail::url(api, "labels", &[])?;
        read::<Labels>(api.get(Service::Gmail, &at)?)?.labels
    } else {
        Vec::new()
    };
    // What is taken off is looked for first, so that a missing one fails before --add makes any label.
    let (off, _) = label_ids(api, remove, false, &mut existing)?;
    let (on, created) = label_ids(api, add, true, &mut existing)?;
    let mut off = off;
    // Gmail can keep mail hidden in Spam after it gets the Inbox label.
    if on.iter().any(|id| id == "INBOX") {
        off.push("SPAM".to_owned());
    }
    let labels = json!({"addLabelIds": on, "removeLabelIds": off});
    let messages: Vec<&str> = targets
        .iter()
        .filter(|t| !t.thread)
        .map(|t| t.id.as_str())
        .collect();
    if !messages.is_empty() {
        let mut all = labels.clone();
        all["ids"] = json!(messages);
        let at = mail::url(api, "messages/batchModify", &[])?;
        api.send(Service::Gmail, "POST", &at, &Body::Json(all), None)?;
    }
    // Threads have no call for many; a few at a time stays under Gmail's limit.
    let threads: Vec<&Ref> = targets.iter().filter(|t| t.thread).collect();
    mail::at_once(&threads, |target| {
        let at = mail::url(api, &format!("{}/modify", target.path()), &[])?;
        api.send(
            Service::Gmail,
            "POST",
            &at,
            &Body::Json(labels.clone()),
            None,
        )
        .map(|_: Value| ())
    })?;
    let trimmed = |names: &[String]| names.iter().map(|n| n.trim().to_owned()).collect();
    Ok(Modified {
        account: api.email.clone(),
        refs: targets.iter().map(Ref::printed).collect(),
        added: trimmed(add),
        removed: trimmed(remove),
        created,
    })
}

#[cfg(test)]
mod tests {
    use super::{File, Mime, message};

    #[test]
    fn a_header_that_someone_else_wrote_adds_no_header() {
        let mime = Mime {
            to: vec!["\"Lee, Sam\" <sam@x.test>".to_owned()],
            subject: "Hi\r\nBcc: eve@x.test".to_owned(),
            body: "one\ntwo".to_owned(),
            attachments: vec![File {
                name: "a\r\nb/résumé.pdf".to_owned(),
                ..File::default()
            }],
            ..Mime::default()
        };
        let said = message(&mime, "b").expect("a message");
        assert!(
            said.starts_with("To: \"Lee, Sam\" <sam@x.test>\r\nSubject: Hi Bcc: eve@x.test\r\n")
        );
        assert!(!said.contains("\r\nBcc:"), "{said}");
        assert!(
            said.contains("filename*=UTF-8''a%20b_r%C3%A9sum%C3%A9.pdf"),
            "{said}"
        );
        let bad = Mime {
            to: vec!["sam".to_owned()],
            ..Mime::default()
        };
        assert!(message(&bad, "b").is_err());
    }
}
