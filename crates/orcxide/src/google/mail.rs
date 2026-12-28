// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-gmail-read.ts
//   src/main/google/google-gmail-message.ts
//   src/main/google/google-gmail-ref.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Mail as a command reads it: threads found with Gmail's own search, a thread or message as text in pages, and its
//! attachments.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::api::Api;
use super::scopes::Service;
use super::{html, text};

/// The threads of one page of a search, without `--limit`.
pub const PAGE_SIZE: u64 = 20;
/// Gmail answers 429 well before 50 reads at once.
const AT_ONCE: usize = 10;
/// The characters of one page of the text of a thread.
const PAGE_CHARS: usize = 16_000;
const FRAMING_CHARS: usize = 300;
const ATTACHMENT_LINE_CHARS: usize = 250;
const MIN_FIRST_TEXT: usize = 2_000;
const HEADER_MAX: usize = 2_000;
/// 5,000 drafts; one further down is shown without its ref.
const DRAFT_PAGES: usize = 10;
/// The most of an attachment that is saved for a command.
pub const DOWNLOAD_MAX: u64 = 25_000_000;

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Body {
    pub data: Option<String>,
    pub attachment_id: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Part {
    #[serde(rename = "partId")]
    pub id: Option<String>,
    pub mime_type: Option<String>,
    pub filename: Option<String>,
    pub headers: Vec<Header>,
    pub body: Option<Body>,
    pub parts: Vec<Self>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub snippet: Option<String>,
    #[serde(default)]
    pub internal_date: Option<String>,
    #[serde(default)]
    pub payload: Option<Part>,
}

#[derive(Debug, Deserialize)]
pub struct Thread {
    pub id: String,
    #[serde(default)]
    pub messages: Vec<Message>,
}

impl Part {
    fn header(&self, name: &str) -> Option<&str> {
        let found = self
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name));
        found.map(|h| h.value.as_str())
    }

    fn named_file(&self) -> bool {
        self.filename
            .as_deref()
            .is_some_and(|name| !name.is_empty())
    }

    /// Senders may leave an attachment unnamed. A container's own text parts are still read.
    fn attachment(&self) -> bool {
        self.named_file()
            || (self.parts.is_empty()
                && self.header("Content-Disposition").is_some_and(|said| {
                    said.trim_start()
                        .to_ascii_lowercase()
                        .starts_with("attachment")
                }))
    }

    fn has_content(&self) -> bool {
        self.body.as_ref().is_some_and(|body| {
            body.data.as_deref().is_some_and(|d| !d.is_empty()) || body.attachment_id.is_some()
        })
    }

    /// A plain version with no payload must not hide the HTML one.
    fn plain(&self) -> bool {
        self.mime_type.as_deref() == Some("text/plain") && self.has_content()
    }
}

impl Message {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.payload.as_ref()?.header(name)
    }

    pub fn labelled(&self, label: &str) -> bool {
        self.label_ids.iter().any(|id| id == label)
    }

    fn sent_at(&self) -> i64 {
        let at = self.internal_date.as_deref();
        at.and_then(|at| at.parse().ok()).unwrap_or(0)
    }
}

/// What a JSON answer of Google holds.
pub fn read<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value)
        .map_err(|_| "Google answered in a shape orcxide does not understand.".to_owned())
}

/// Do `act` with each of `items`, a few at a time, in their order. The first failure ends it.
pub fn at_once<T: Sync, R: Send>(
    items: &[T],
    act: impl Fn(&T) -> Result<R, String> + Sync,
) -> Result<Vec<R>, String> {
    let mut all = Vec::with_capacity(items.len());
    for some in items.chunks(AT_ONCE) {
        let done: Vec<Result<R, String>> = std::thread::scope(|scope| {
            let act = &act;
            let mut running = Vec::new();
            for item in some {
                running.push(scope.spawn(move || act(item)));
            }
            running
                .into_iter()
                .map(|one| {
                    one.join()
                        .unwrap_or_else(|_| Err("A request failed.".to_owned()))
                })
                .collect()
        });
        for one in done {
            all.push(one?);
        }
    }
    Ok(all)
}

/// The address of something of the signed-in mail.
pub fn url(api: &Api, path: &str, query: &[(&str, &str)]) -> Result<String, String> {
    let at = format!("{}/{path}", api.host.ends.gmail);
    let parsed = if query.is_empty() {
        url::Url::parse(&at)
    } else {
        url::Url::parse_with_params(&at, query)
    };
    parsed.map(Into::into).map_err(|error| error.to_string())
}

fn thread_or_message(wanted: &str) -> bool {
    !wanted.is_empty() && wanted.chars().all(|c| c.is_ascii_alphanumeric())
}

/// A thread or a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub thread: bool,
    pub id: String,
}

impl Ref {
    pub fn printed(&self) -> String {
        format!(
            "gmail:{}:{}",
            if self.thread { "thread" } else { "msg" },
            self.id
        )
    }

    pub fn path(&self) -> String {
        format!(
            "{}/{}",
            if self.thread { "threads" } else { "messages" },
            self.id
        )
    }
}

const LINK: &str = "https://mail.google.com/";
const UNREADABLE_LINK: &str = "orcxide can't read the id in that Gmail link. Find the mail with `orcxide gmail search` by its subject, or with rfc822msgid:<Message-ID>, and use the ref it prints.";
const TOKEN_ALPHABET: &str = "BCDFGHJKLMNPQRSTVWXZbcdfghjklmnpqrstvwxz";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The API id of the view token that newer links of Gmail end in: the id as `f:<n>`, base64, rewritten as a base-40
/// number in consonants.
fn view_token(token: &str) -> Option<Ref> {
    if !(20..=200).contains(&token.len()) {
        return None;
    }
    // The number in base 64, the lowest digit first.
    let mut digits: Vec<u32> = Vec::new();
    for c in token.chars() {
        let mut carry = u32::try_from(TOKEN_ALPHABET.find(c)?).ok()?;
        for digit in &mut digits {
            let all = *digit * 40 + carry;
            *digit = all % 64;
            carry = all / 64;
        }
        while carry > 0 {
            digits.push(carry % 64);
            carry /= 64;
        }
    }
    let encoded: String = digits
        .iter()
        .rev()
        .map(|&digit| char::from(BASE64[digit as usize]))
        .collect();
    let whole = &encoded[..encoded.len() - usize::from(encoded.len() % 4 == 1)];
    let payload = String::from_utf8(
        STANDARD_NO_PAD
            .decode(whole)
            .or_else(|_| STANDARD.decode(whole))
            .ok()?,
    )
    .ok()?;
    let (kind, number) = payload.split_once(':')?;
    // "thread-a:" tokens carry no API id.
    let thread = match kind {
        "thread-f" | "f" => true,
        "msg-f" => false,
        _ => return None,
    };
    let number: u64 = number.parse().ok()?;
    Some(Ref {
        thread,
        id: format!("{number:x}"),
    })
}

fn hex_id(text: &str) -> bool {
    text.len() == 16 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// A Gmail id as it is printed, a bare id, or a link of Gmail to a thread or a message.
pub fn parse_ref(given: &str) -> Result<Ref, String> {
    let trimmed = given.trim();
    for (start, thread) in [("gmail:thread:", true), ("gmail:msg:", false)] {
        if let Some(id) = trimmed
            .strip_prefix(start)
            .filter(|id| thread_or_message(id))
        {
            return Ok(Ref {
                thread,
                id: id.to_owned(),
            });
        }
    }
    if trimmed.starts_with(LINK) {
        // The id is the last part of what follows `#`.
        let fragment = url::Url::parse(trimmed)
            .ok()
            .and_then(|url| url.fragment().map(str::to_owned))
            .unwrap_or_default();
        let segments: Vec<&str> = fragment
            .split('?')
            .next()
            .unwrap_or_default()
            .split('/')
            .collect();
        if matches!(segments[0], "search" | "label") && segments.len() < 3 {
            return Err(UNREADABLE_LINK.to_owned());
        }
        let last = segments.last().copied().unwrap_or_default();
        if hex_id(last) {
            return Ok(Ref {
                thread: true,
                id: last.to_ascii_lowercase(),
            });
        }
        return view_token(last).ok_or_else(|| UNREADABLE_LINK.to_owned());
    }
    if hex_id(trimmed) {
        return Ok(Ref {
            thread: true,
            id: trimmed.to_owned(),
        });
    }
    Err(format!(
        "\"{}\" isn't a Gmail id. Use gmail:thread:… or gmail:msg:… from `orcxide gmail search`.",
        text::clip(trimmed, 80)
    ))
}

/// What a link of Gmail says of its account.
enum Hint {
    Named(String),
    /// A slot of the browser, as `/u/1/`.
    Slot,
}

fn link_account(given: &str) -> Option<Hint> {
    let parsed = url::Url::parse(given.trim()).ok()?;
    if !given.trim().starts_with(LINK) {
        return None;
    }
    let user = parsed.query_pairs().find(|(k, _)| k == "authuser");
    let user = user.map(|(_, v)| v.into_owned());
    let slot = parsed
        .path()
        .strip_prefix("/mail/u/")
        .and_then(|rest| rest.split('/').next())
        .filter(|user| !user.is_empty())
        .map(|user| user.replace("%40", "@"));
    let named = [&user, &slot]
        .into_iter()
        .flatten()
        .find(|v| v.contains('@'));
    named.map_or_else(
        || (user.is_some() || slot.is_some()).then_some(Hint::Slot),
        |email| Some(Hint::Named(email.to_lowercase())),
    )
}

/// The account that the links of Gmail among `refs` pick when `--account` is missing: the one that a link names, else
/// the only one that the caller may use when a link carries a browser slot.
pub fn link_picks(
    refs: &[&str],
    accounts: impl FnOnce() -> Result<Vec<String>, String>,
) -> Result<Option<String>, String> {
    // A link that can't be read says so before any question of accounts.
    for given in refs.iter().filter(|given| given.trim().starts_with(LINK)) {
        parse_ref(given)?;
    }
    let hints: Vec<Hint> = refs
        .iter()
        .filter_map(|given| link_account(given))
        .collect();
    let mut named: Vec<&str> = hints
        .iter()
        .filter_map(|hint| match hint {
            Hint::Named(email) => Some(email.as_str()),
            Hint::Slot => None,
        })
        .collect();
    named.sort_unstable();
    named.dedup();
    if named.len() > 1 {
        return Err(format!(
            "Those Gmail links are from different accounts ({}). Use one account per command.",
            named.join(", ")
        ));
    }
    if let Some(named) = named.first() {
        return Ok(Some((*named).to_owned()));
    }
    if hints.is_empty() {
        return Ok(None);
    }
    let emails = accounts()?;
    match emails.as_slice() {
        [only] => Ok(Some(only.clone())),
        [] => Err("No Google account is connected on this computer. Ask your owner to connect one in orcxide.".to_owned()),
        _ => Err(format!(
            "That Gmail link's /u/N/ is the browser's account slot, not an account. Pass --account with one of: {}.",
            emails.join(", ")
        )),
    }
}

#[derive(Debug, Serialize)]
pub struct Found {
    #[serde(rename = "ref")]
    pub id: String,
    pub subject: String,
    pub from: String,
    pub at: i64,
    pub snippet: String,
    pub messages: usize,
    pub unread: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Search {
    pub account: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimate: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub spam_and_trash_left_out: bool,
    pub threads: Vec<Found>,
}

/// Whether a search names Spam or Trash, which Gmail leaves out otherwise.
fn looks_in_spam_or_trash(query: &str) -> bool {
    let pattern = |pattern: &str| Regex::new(pattern).expect("a pattern");
    let places = pattern(r#"(?i)\b((?:in|is|label):[(\{]?)"([^"\s]*)""#);
    let quoted = pattern(r#""[^"]*""#);
    // An excluded group, or one that belongs to another operator, as in subject:(…).
    let group = pattern(r"(?i)(?:-|\b(\w+):)[(\{](?:[^(){}]|[(\{][^(){}]*[)\}])*[)\}]");
    let named = pattern(
        r"(?i)(?:^|[\s(\{])(?:in|is|label):(?:[(\{](?:[^(){}]*[^\w(){}\-])?)?(?:anywhere|spam|trash)(?:$|[^\w/\-])",
    );
    let query = places.replace_all(query, "$1$2");
    let query = quoted.replace_all(&query, " ");
    let query = group.replace_all(&query, |found: &regex::Captures| {
        let operator = found.get(1).map(|m| m.as_str().to_ascii_lowercase());
        if matches!(operator.as_deref(), Some("in" | "is" | "label")) {
            found[0].to_owned()
        } else {
            " ".to_owned()
        }
    });
    named.is_match(&query)
}

pub fn search(
    api: &Api,
    query: &str,
    page: Option<&str>,
    limit: Option<u64>,
) -> Result<Search, String> {
    #[derive(Deserialize)]
    struct Id {
        id: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct List {
        #[serde(default)]
        threads: Vec<Id>,
        next_page_token: Option<String>,
        result_size_estimate: Option<u64>,
    }
    let most = limit.unwrap_or(PAGE_SIZE).min(50).to_string();
    let mut asked = vec![("q", query), ("maxResults", most.as_str())];
    asked.extend(page.map(|page| ("pageToken", page)));
    let list: List = read(api.get(Service::Gmail, &url(api, "threads", &asked)?)?)?;
    let threads = at_once(&list.threads, |one| {
        let asked = [
            ("format", "metadata"),
            ("metadataHeaders", "From"),
            ("metadataHeaders", "Subject"),
            ("metadataHeaders", "Date"),
        ];
        let at = url(api, &format!("threads/{}", one.id), &asked)?;
        api.find(Service::Gmail, &at)?
            .map(read::<Thread>)
            .transpose()
    })?;
    let threads = threads.into_iter().flatten().filter_map(|thread| {
        let (oldest, newest) = (thread.messages.first()?, thread.messages.last()?);
        Some(Found {
            id: format!("gmail:thread:{}", thread.id),
            subject: oldest.header("Subject").unwrap_or_default().to_owned(),
            from: newest.header("From").unwrap_or_default().to_owned(),
            at: newest.sent_at(),
            // Gmail's snippets keep the references of HTML.
            snippet: html::to_text(newest.snippet.as_deref().unwrap_or_default()),
            messages: thread.messages.len(),
            unread: thread.messages.iter().any(|m| m.labelled("UNREAD")),
        })
    });
    Ok(Search {
        account: api.email.clone(),
        estimate: list.result_size_estimate,
        next_page_token: list.next_page_token,
        spam_and_trash_left_out: !looks_in_spam_or_trash(query),
        threads: threads.collect(),
    })
}

/// The part that the `start` parameter of `multipart/related` names.
fn named_root(related: &Part) -> Option<&Part> {
    let kind = related.header("Content-Type")?;
    // A quoted value is one token.
    let parameter =
        Regex::new(r#";\s*([^\s=;]+)\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^\s;]+))"#).expect("a pattern");
    let root = parameter
        .captures_iter(kind)
        .find(|found| found[1].eq_ignore_ascii_case("start"))?;
    let root = root.get(2).or_else(|| root.get(3))?.as_str();
    related.parts.iter().find(|part| {
        part.header("Content-ID")
            .is_some_and(|id| id.trim() == root)
    })
}

fn text_parts(part: &Part, skipped: fn(&Part) -> bool) -> Vec<&Part> {
    if skipped(part) {
        return Vec::new();
    }
    if part.plain() || part.mime_type.as_deref() == Some("text/html") {
        return vec![part];
    }
    if part.mime_type.as_deref() == Some("multipart/related") {
        let root = named_root(part);
        let found = root.map_or_default(|root| text_parts(root, skipped));
        if !found.is_empty() {
            return found;
        }
        return part
            .parts
            .iter()
            .filter(|p| !root.is_some_and(|root| std::ptr::eq(root, *p)))
            .map(|p| text_parts(p, skipped))
            .find(|found| found.iter().any(|p| p.has_content()))
            .unwrap_or_default();
    }
    let found: Vec<&Part> = part
        .parts
        .iter()
        .flat_map(|p| text_parts(p, skipped))
        .collect();
    // Many senders put both versions of one text directly under multipart/mixed.
    let versions = part.mime_type.as_deref() == Some("multipart/alternative")
        || part.parts.iter().any(|p| p.plain() && !skipped(p));
    let plain: Vec<&Part> = found
        .iter()
        .copied()
        .filter(|p| versions && p.plain())
        .collect();
    if plain.is_empty() { found } else { plain }
}

/// The text parts to show, in the order of the message.
fn body_parts(payload: &Part) -> Vec<&Part> {
    let found = text_parts(payload, Part::attachment);
    // A message whose only text is an unnamed attachment still shows it.
    if found.is_empty() {
        text_parts(payload, Part::named_file)
    } else {
        found
    }
}

fn decode(data: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD
        .decode(data.trim_end_matches('='))
        .unwrap_or_default()
}

fn attachment_url(api: &Api, message: &str, attachment: &str) -> Result<String, String> {
    let escaped =
        |id: &str| url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>();
    url(
        api,
        &format!(
            "messages/{}/attachments/{}",
            escaped(message),
            escaped(attachment)
        ),
        &[],
    )
}

#[derive(Deserialize)]
struct Data {
    data: String,
}

/// The text of a message from its body parts, any of which Gmail may keep behind an attachment id.
pub fn body_text(api: &Api, message: &Message, keep_space: bool) -> Result<String, String> {
    let mut texts = Vec::new();
    for part in message.payload.as_ref().map_or_default(body_parts) {
        let body = part.body.as_ref();
        let inline = body.and_then(|b| b.data.clone()).filter(|d| !d.is_empty());
        let data = match (inline, body.and_then(|b| b.attachment_id.as_deref())) {
            (None, Some(id)) => {
                let at = attachment_url(api, &message.id, id)?;
                read::<Data>(api.get(Service::Gmail, &at)?)?.data
            }
            (inline, _) => inline.unwrap_or_default(),
        };
        let said = String::from_utf8_lossy(&decode(&data)).into_owned();
        texts.push(if part.mime_type.as_deref() == Some("text/html") {
            html::to_text(&said)
        } else {
            said
        });
    }
    let text = texts.join("\n");
    Ok(if keep_space {
        text
    } else {
        text.trim().to_owned()
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Attachment {
    #[serde(rename = "ref")]
    pub id: String,
    pub name: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// The attachments of a message, each with the body that holds its bytes.
fn attachment_parts(message: &Message) -> Vec<(Attachment, &Body)> {
    let Some(payload) = &message.payload else {
        return Vec::new();
    };
    let shown = body_parts(payload);
    let mut found = Vec::new();
    let mut left = vec![payload];
    while let Some(node) = left.pop() {
        left.extend(node.parts.iter().rev());
        // Gmail gives the top part an empty id.
        let part = node.id.as_deref().filter(|id| !id.is_empty());
        let part = part.or_else(|| std::ptr::eq(node, payload).then_some("top"));
        let listed = node.named_file()
            || (node.attachment() && !shown.iter().any(|p| std::ptr::eq(*p, node)));
        let (Some(body), Some(part), true) = (&node.body, part, listed) else {
            continue;
        };
        if body.attachment_id.is_none() && body.data.is_none() {
            continue;
        }
        let attachment = Attachment {
            id: format!("gmail:att:{}:{part}", message.id),
            // The name that Gmail itself shows for one.
            name: node
                .filename
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "noname".to_owned()),
            kind: node.mime_type.clone(),
            size: body.size,
        };
        found.push((attachment, body));
    }
    found
}

pub fn attachments(message: &Message) -> Vec<Attachment> {
    attachment_parts(message)
        .into_iter()
        .map(|(a, _)| a)
        .collect()
}

/// The bytes of one attachment of at most `most`, found by its message and part: the ids of Gmail change.
pub fn download(api: &Api, given: &str, most: u64) -> Result<(Attachment, Vec<u8>), String> {
    let wanted = given.trim();
    let message = wanted
        .strip_prefix("gmail:att:")
        .and_then(|rest| rest.split_once(':'))
        .filter(|(message, part)| {
            thread_or_message(message)
                && (*part == "top" || part.chars().all(|c| c.is_ascii_digit() || c == '.'))
                && !part.is_empty()
        })
        .map(|(message, _)| message)
        .ok_or(
            "Name an attachment as `orcxide gmail read` lists it: gmail:att:<message>:<part>.",
        )?;
    let at = url(api, &format!("messages/{message}"), &[("format", "full")])?;
    let message: Message = read(api.get(Service::Gmail, &at)?)?;
    let (attachment, body) = attachment_parts(&message)
        .into_iter()
        .find(|(a, _)| a.id == wanted)
        .ok_or("That message has no such attachment.")?;
    let fits = |size: u64| {
        if size > most {
            return Err(format!(
                "{} is larger than {} MB, more than orcxide hands an agent at once; open it in Gmail.",
                attachment.name,
                most / 100_000 / 10
            ));
        }
        Ok(())
    };
    // Gmail may leave the size out, so the decoded bytes are checked too.
    fits(attachment.size.unwrap_or(0))?;
    let bytes = match &body.attachment_id {
        None => decode(body.data.as_deref().unwrap_or_default()),
        Some(id) => {
            let at = attachment_url(api, &message.id, id)?;
            // As base64 inside JSON.
            let answer = api.bytes(Service::Gmail, &at, most * 4 / 3 + 65_536)?;
            let answer: Data = serde_json::from_slice(&answer)
                .map_err(|_| "Google answered in a shape orcxide does not understand.")?;
            decode(&answer.data)
        }
    };
    fits(bytes.len() as u64)?;
    Ok((attachment, bytes))
}

#[derive(Debug, Serialize)]
pub struct Range {
    pub from: usize,
    pub to: usize,
    pub of: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    #[serde(rename = "ref")]
    pub id: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub draft_in_trash: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft_ref: Option<String>,
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cc: String,
    pub at: i64,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Range>,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Read {
    pub account: String,
    #[serde(rename = "ref")]
    pub id: String,
    pub subject: String,
    pub messages: Vec<Shown>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

fn clipped(value: Option<&str>) -> String {
    let value = value.unwrap_or_default();
    if value.chars().count() > HEADER_MAX {
        format!("{} (cut)", text::clip(value, HEADER_MAX))
    } else {
        value.to_owned()
    }
}

/// A message does not name its draft, so the drafts are listed until each one shown is found.
fn add_draft_refs(api: &Api, shown: &mut [Shown]) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Draft {
        id: String,
        message: Message,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Drafts {
        #[serde(default)]
        drafts: Vec<Draft>,
        next_page_token: Option<String>,
    }
    let mut page: Option<String> = None;
    for _ in 0..DRAFT_PAGES {
        if !shown.iter().any(|m| m.draft && m.draft_ref.is_none()) {
            break;
        }
        let mut asked = vec![("maxResults", "500"), ("includeSpamTrash", "true")];
        asked.extend(page.as_deref().map(|page| ("pageToken", page)));
        let list: Drafts = read(api.get(Service::Gmail, &url(api, "drafts", &asked)?)?)?;
        for draft in list.drafts {
            let id = format!("gmail:msg:{}", draft.message.id);
            if let Some(found) = shown.iter_mut().find(|m| m.draft && m.id == id) {
                found.draft_ref = Some(format!("gmail:draft:{}", draft.id));
            }
        }
        page = list.next_page_token;
        if page.is_none() {
            break;
        }
    }
    Ok(())
}

/// A thread or message as text; `offset` pages through its bodies, the oldest first.
pub fn thread(api: &Api, given: &str, offset: usize) -> Result<Read, String> {
    let target = parse_ref(given)?;
    let at = url(api, &target.path(), &[("format", "full")])?;
    let found = api.get(Service::Gmail, &at)?;
    let messages = if target.thread {
        read::<Thread>(found)?.messages
    } else {
        vec![read(found)?]
    };
    let (mut seen, mut printed) = (0, 0);
    let mut next = None;
    let mut shown: Vec<Shown> = Vec::new();
    for message in &messages {
        if next.is_some() {
            break;
        }
        let from = clipped(message.header("From"));
        let to = clipped(message.header("To"));
        let cc = clipped(message.header("Cc"));
        let attachments = attachments(message);
        let draft = message.labelled("DRAFT");
        // Headers and the lines of attachments share the page, so what is printed stays under the cap.
        let framing = FRAMING_CHARS
            + [&from, &to, &cc]
                .iter()
                .map(|h| h.chars().count())
                .sum::<usize>()
            + (attachments.len() + usize::from(draft)) * ATTACHMENT_LINE_CHARS;
        let room = PAGE_CHARS.saturating_sub(printed + framing);
        if !shown.is_empty() && room == 0 {
            next = Some(seen);
            break;
        }
        let body = body_text(api, message, false)?;
        let length = body.chars().count();
        let before = seen;
        // An empty body takes one place, so that a page of attachments alone moves on.
        seen += length.max(1);
        if offset >= seen {
            continue;
        }
        let start = offset.saturating_sub(before);
        let said: String = body
            .chars()
            .skip(start)
            .take(room.max(MIN_FIRST_TEXT))
            .collect();
        let end = start + said.chars().count();
        printed += end - start + framing;
        if end < length {
            next = Some(before + end);
        }
        shown.push(Shown {
            id: format!("gmail:msg:{}", message.id),
            draft,
            draft_in_trash: draft && message.labelled("TRASH"),
            draft_ref: None,
            from,
            to,
            cc,
            at: message.sent_at(),
            body: said,
            part: (start > 0 || end < length).then_some(Range {
                from: start,
                to: end,
                of: length,
            }),
            attachments,
        });
    }
    // The ref is an extra: without it the mail still reads.
    let _ = add_draft_refs(api, &mut shown);
    let first = messages.first();
    Ok(Read {
        account: api.email.clone(),
        id: first.map_or_else(
            || target.printed(),
            |first| format!("gmail:thread:{}", first.thread_id),
        ),
        subject: first
            .and_then(|first| first.header("Subject"))
            .unwrap_or_default()
            .to_owned(),
        messages: shown,
        next_offset: next,
    })
}
