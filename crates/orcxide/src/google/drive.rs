// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-drive.ts
//   src/main/google/google-drive-files.ts
//   src/main/google/google-drive-read.ts
//   src/shared/rpc-contract/google-files-params.ts
//   src/shared/tool-output-limits.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Files of Drive as the Drive, Docs and Sheets commands name them: found, read, uploaded, filed and shared. Nothing
//! here deletes a file.

use std::io::Write as _;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::api::{Api, Body};
use super::mail::read;
use super::scopes::Service;
use super::{sheets, text, zone};

pub const FOLDER_TYPE: &str = "application/vnd.google-apps.folder";
pub const DOC_TYPE: &str = "application/vnd.google-apps.document";
pub const SHEET_TYPE: &str = "application/vnd.google-apps.spreadsheet";
pub const SLIDES_TYPE: &str = "application/vnd.google-apps.presentation";
const SHORTCUT_TYPE: &str = "application/vnd.google-apps.shortcut";
pub const FILE_FIELDS: &str = "id,name,mimeType,modifiedTime,size,owners(displayName,emailAddress),webViewLink,parents,shortcutDetails(targetId,targetResourceKey)";

/// The most that one upload carries.
pub const UPLOAD_MAX: u64 = 583_584;
/// Google's own limit on an export, for what is read.
const READ_MAX: u64 = 10 * 1024 * 1024;
/// The most that is saved to disk.
pub const DOWNLOAD_MAX: u64 = 25_000_000;
/// How many files a list shows.
const PAGE_SIZE: u64 = 20;
/// What one page of a long text holds, in UTF-16 units as Google counts.
const PAGE_CHARS: usize = 16_000;
const MAX_FOLDER_PAGES: usize = 20;
const MAX_CANDIDATES: usize = 5;

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Owner {
    display_name: Option<String>,
    email_address: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Shortcut {
    target_id: Option<String>,
    target_resource_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveFile {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    modified_time: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    owners: Vec<Owner>,
    #[serde(default)]
    web_view_link: Option<String>,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    shortcut_details: Option<Shortcut>,
}

/// A file as every answer names it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    /// What a link with a resource key needs on each request.
    #[serde(skip)]
    pub headers: Vec<(String, String)>,
}

pub fn summarize(file: &DriveFile) -> Summary {
    Summary {
        id: file.id.clone(),
        name: file.name.clone(),
        mime_type: file.mime_type.clone(),
        modified_at: file.modified_time.as_deref().and_then(zone::instant),
        size: file.size.as_deref().and_then(|size| size.parse().ok()),
        owner: file.owners.first().map(|owner| {
            owner
                .email_address
                .clone()
                .or_else(|| owner.display_name.clone())
                .unwrap_or_default()
        }),
        link: file.web_view_link.clone(),
    }
}

/// The first of `text`, up to `most`, without cutting a character.
fn short(text: &str, most: usize) -> &str {
    text::clip(text, most)
}

const fn id_shaped(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The first run of the characters of an id at the start of `text`.
fn leading_id(text: &str) -> Option<&str> {
    let end = text.find(|c| !id_shaped(c)).unwrap_or(text.len());
    Some(&text[..end]).filter(|id| !id.is_empty())
}

/// The id in a path of Drive, Docs or Sheets.
fn linked_id(path: &str) -> Option<&str> {
    let parts: Vec<&str> = path.split('/').collect();
    let kinds = [
        "document",
        "spreadsheets",
        "presentation",
        "drawings",
        "forms",
        "file",
    ];
    for (at, part) in parts.iter().enumerate() {
        if kinds.contains(part) {
            let mut next = at + 1;
            if parts.get(next) == Some(&"u")
                && parts
                    .get(next + 1)
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            {
                next += 2;
            }
            if parts.get(next) == Some(&"d")
                && let Some(id) = parts.get(next + 1).and_then(|id| leading_id(id))
            {
                return Some(id);
            }
        }
    }
    parts
        .windows(2)
        .find(|pair| pair[0] == "folders")
        .and_then(|pair| leading_id(pair[1]))
}

/// The id in a Drive, Docs or Sheets link, or the id itself; `None` for anything else.
pub fn id_of(given: &str) -> Result<Option<String>, String> {
    const NONE: &str = "That Google link has no file id orcxide can use. Use the id `orcxide drive search` prints.";
    let trimmed = given.trim();
    let linked = ["docs", "drive", "sheets"]
        .iter()
        .any(|host| trimmed.starts_with(&format!("https://{host}.google.com/")));
    if linked {
        // A URL drops line breaks and tabs, which would glue the next pasted line onto the id.
        let first = trimmed.split(['\t', '\r', '\n']).next().unwrap_or_default();
        let url = url::Url::parse(first).map_err(|_| NONE.to_owned())?;
        if let Some(id) = linked_id(url.path()) {
            return Ok(Some(id.to_owned()));
        }
        return url
            .query_pairs()
            .find(|(name, _)| name == "id")
            .and_then(|(_, value)| leading_id(&value).map(str::to_owned))
            .map(Some)
            .ok_or_else(|| NONE.to_owned());
    }
    // Ids of Drive are long; a short word is the name of a folder, never an id.
    let shaped = trimmed.len() >= 19 && trimmed.chars().all(id_shaped);
    Ok(shaped.then(|| trimmed.to_owned()))
}

pub fn require_id(given: &str, what: &str) -> Result<String, String> {
    id_of(given)?.ok_or_else(|| {
        format!(
            "\"{}\" isn't a Google {what} id or link. `orcxide drive search <words>` finds one.",
            short(given.trim(), 80)
        )
    })
}

/// A file named by an id or a link, with the header that carries the resource key of a link: Drive hides a file that
/// is shared by link from a reader who has not opened it yet, unless every request names the key.
#[derive(Debug, Clone)]
pub struct DriveRef {
    pub id: String,
    pub link: Option<String>,
    pub headers: Vec<(String, String)>,
}

fn drive_ref(id: String, key: Option<&str>) -> DriveRef {
    match key.filter(|key| !key.is_empty() && key.chars().all(id_shaped)) {
        Some(key) => DriveRef {
            link: Some(format!(
                "https://drive.google.com/file/d/{id}/view?resourcekey={key}"
            )),
            headers: vec![(
                "X-Goog-Drive-Resource-Keys".to_owned(),
                format!("{id}/{key}"),
            )],
            id,
        },
        None => DriveRef {
            id,
            link: None,
            headers: Vec::new(),
        },
    }
}

pub fn require_ref(given: &str) -> Result<DriveRef, String> {
    let id = require_id(given, "file")?;
    let key = url::Url::parse(given.trim()).ok().and_then(|url| {
        url.query_pairs()
            .find(|(name, _)| name == "resourcekey")
            .map(|(_, value)| value.into_owned())
    });
    Ok(drive_ref(id, key.as_deref()))
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The address of something under `base`, with the options of Drive for files in shared drives too.
pub fn address(base: &str, path: &str, query: &[(&str, &str)]) -> Result<String, String> {
    let all = std::iter::once(&("supportsAllDrives", "true"))
        .chain(query)
        .copied()
        .collect::<Vec<_>>();
    url::Url::parse_with_params(&format!("{base}{path}"), all)
        .map(Into::into)
        .map_err(|error| error.to_string())
}

fn file_url(api: &Api, id: &str, suffix: &str, query: &[(&str, &str)]) -> Result<String, String> {
    address(
        &api.host.ends.drive,
        &format!("/files/{}{suffix}", sheets::encoded(id)),
        query,
    )
}

fn find_file(
    api: &Api,
    id: &str,
    headers: &[(String, String)],
) -> Result<Option<DriveFile>, String> {
    let url = file_url(api, id, "", &[("fields", FILE_FIELDS)])?;
    api.find_with(Service::Drive, &url, headers)?
        .map(read)
        .transpose()
}

fn unseen(api: &Api, id: &str) -> String {
    format!(
        "No Drive file {id} that {} can see. Check the id, or whether it was shared with this account.",
        api.email
    )
}

pub fn get_file(api: &Api, id: &str, headers: &[(String, String)]) -> Result<DriveFile, String> {
    find_file(api, id, headers)?.ok_or_else(|| unseen(api, id))
}

fn inline_name(name: &str) -> String {
    let mut flat = String::new();
    let mut gap = false;
    for c in name.chars() {
        if matches!(c, '\r' | '\n' | '"') {
            if !gap {
                flat.push(' ');
            }
            gap = true;
        } else {
            flat.push(c);
            gap = false;
        }
    }
    short(&flat, 120).to_owned()
}

#[derive(Deserialize)]
struct Named {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FolderPage {
    #[serde(default)]
    files: Vec<Named>,
    #[serde(default)]
    next_page_token: Option<String>,
    #[serde(default)]
    incomplete_search: bool,
}

/// A folder by id, link, name, or "root" for My Drive. A name that several have is refused, and so is, for a write,
/// a search that Drive did not finish.
pub fn resolve_folder(api: &Api, given: &str, searching: bool) -> Result<Folder, String> {
    let trimmed = given.trim();
    if ["root", "my drive"].contains(&trimmed.to_ascii_lowercase().as_str()) {
        return Ok(Folder {
            id: "root".to_owned(),
            name: "My Drive".to_owned(),
            headers: Vec::new(),
        });
    }
    let id = id_of(trimmed)?;
    if let Some(id) = &id {
        // A bare word shaped like an id may be the name of a folder instead; a link only ever names an id.
        let headers = if searching && id != trimmed {
            require_ref(trimmed)?.headers
        } else {
            Vec::new()
        };
        let file = if id == trimmed {
            find_file(api, id, &[])?
        } else {
            Some(get_file(api, id, &headers)?)
        };
        if let Some(file) = file {
            if file.mime_type != FOLDER_TYPE {
                return Err(format!(
                    "{} is a file, not a folder.",
                    inline_name(&file.name)
                ));
            }
            return Ok(Folder {
                id: file.id,
                name: file.name,
                headers,
            });
        }
    }
    named_folder(api, trimmed, searching, id.as_deref())
}

/// The one folder of that name.
fn named_folder(
    api: &Api,
    trimmed: &str,
    searching: bool,
    id_given: Option<&str>,
) -> Result<Folder, String> {
    let wanted = format!(
        "mimeType = '{FOLDER_TYPE}' and name = {} and trashed = false",
        quoted(trimmed)
    );
    let fields = if searching {
        "files(id,name)"
    } else {
        "nextPageToken,incompleteSearch,files(id,name)"
    };
    let mut matches: Vec<Named> = Vec::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let size = MAX_CANDIDATES.to_string();
        let mut query = vec![
            ("q", wanted.as_str()),
            ("fields", fields),
            ("pageSize", size.as_str()),
            ("includeItemsFromAllDrives", "true"),
            ("corpora", "allDrives"),
        ];
        if let Some(token) = &token {
            query.push(("pageToken", token));
        }
        let url = address(&api.host.ends.drive, "/files", &query)?;
        let page: FolderPage = read(api.get(Service::Drive, &url)?)?;
        for folder in page.files {
            if matches.len() < MAX_CANDIDATES && !matches.iter().any(|m| m.id == folder.id) {
                matches.push(folder);
            }
        }
        if matches.len() > 1 {
            let ids: Vec<&str> = matches.iter().map(|m| m.id.as_str()).collect();
            return Err(format!(
                "Several folders are named \"{}\". Pass one of their ids ({}).",
                inline_name(trimmed),
                ids.join(", ")
            ));
        }
        // A search may show some of what there is. A write needs one certain target.
        if searching {
            break;
        }
        let next = page.next_page_token.filter(|next| !next.is_empty());
        if page.incomplete_search
            || next
                .as_ref()
                .is_some_and(|next| tokens.contains(next) || tokens.len() + 1 >= MAX_FOLDER_PAGES)
        {
            return Err(format!(
                "Drive returned an incomplete folder search for \"{}\". Pass the folder id or link.",
                inline_name(trimmed)
            ));
        }
        let Some(next) = next else { break };
        tokens.push(next.clone());
        token = Some(next);
    }
    match matches.pop() {
        Some(only) => Ok(Folder {
            id: only.id,
            name: only.name,
            headers: Vec::new(),
        }),
        None => Err(id_given.map_or_else(
            || format!(
                "No folder named \"{}\" in {}'s Drive. `orcxide drive search` finds it; `orcxide drive mkdir` makes one.",
                inline_name(trimmed),
                api.email
            ),
            |id| unseen(api, id),
        )),
    }
}

/// One body of several parts: what is said of the file as JSON, then its bytes.
pub fn multipart(metadata: &Value, content: &str, bytes: &[u8]) -> Result<Body, String> {
    let random = crate::bot_tool_oauth::random().map_err(|error| error.to_string())?;
    let boundary = format!("orcxide-{random}");
    let mut body = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n\
         --{boundary}\r\nContent-Type: {content}\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--").as_bytes());
    Ok(Body::Raw(
        format!("multipart/related; boundary={boundary}"),
        body,
    ))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub account: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
    pub files: Vec<Summary>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub incomplete_search: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    #[serde(default)]
    files: Vec<DriveFile>,
    #[serde(default)]
    next_page_token: Option<String>,
    #[serde(default)]
    incomplete_search: bool,
}

/// Files by words in their name or text, those of a folder, or the newest ones.
pub fn search(
    api: &Api,
    words: Option<&str>,
    folder: Option<&str>,
    page: Option<&str>,
    limit: Option<u64>,
) -> Result<List, String> {
    if limit.is_some_and(|limit| limit > 50) {
        return Err("--limit is at most 50.".to_owned());
    }
    let folder = folder
        .map(|folder| resolve_folder(api, folder, true))
        .transpose()?;
    let words = words.map(str::trim).filter(|words| !words.is_empty());
    if words.is_some_and(|words| words.chars().count() > 500) {
        return Err("Search for at most 500 characters.".to_owned());
    }
    let mut terms = Vec::new();
    if let Some(words) = words {
        let words = quoted(words);
        terms.push(format!(
            "(name contains {words} or fullText contains {words})"
        ));
    }
    if let Some(folder) = &folder {
        terms.push(format!("{} in parents", quoted(&folder.id)));
    }
    terms.push("trashed = false".to_owned());
    let terms = terms.join(" and ");
    let fields = format!("nextPageToken,incompleteSearch,files({FILE_FIELDS})");
    let size = limit.unwrap_or(PAGE_SIZE).to_string();
    let mut query = vec![
        ("q", terms.as_str()),
        ("fields", fields.as_str()),
        ("pageSize", size.as_str()),
        ("includeItemsFromAllDrives", "true"),
        ("corpora", "allDrives"),
    ];
    // Words come by relevance; a folder or the recent files read best newest first.
    if words.is_none() {
        let order = if folder.is_some() {
            "folder,name"
        } else {
            "modifiedTime desc"
        };
        query.push(("orderBy", order));
    }
    if let Some(page) = page.filter(|page| !page.is_empty()) {
        query.push(("pageToken", page));
    }
    let url = address(&api.host.ends.drive, "/files", &query)?;
    let headers = folder.as_ref().map(|folder| folder.headers.clone());
    let answer = api
        .find_with(Service::Drive, &url, headers.as_deref().unwrap_or_default())?
        .ok_or("Google found nothing there.")?;
    let page: Page = read(answer)?;
    Ok(List {
        account: api.email.clone(),
        folder,
        files: page.files.iter().map(summarize).collect(),
        incomplete_search: page.incomplete_search,
        next_page_token: page.next_page_token.filter(|token| !token.is_empty()),
    })
}

/// A file that was made, moved or shared.
#[derive(Debug, Serialize)]
pub struct Written {
    pub account: String,
    pub file: Summary,
    pub done: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
}

/// The type of a file by the ending of its name, and what Google can make of it.
fn upload_type(extension: &str) -> Option<(&'static str, Option<&'static str>)> {
    let office = |kind: &str| export_of(kind).map_or("", |(mime, _)| mime);
    Some(match extension {
        "pdf" => ("application/pdf", None),
        "txt" => ("text/plain", Some(DOC_TYPE)),
        "md" => ("text/markdown", Some(DOC_TYPE)),
        "html" => ("text/html", Some(DOC_TYPE)),
        "docx" => (office(DOC_TYPE), Some(DOC_TYPE)),
        "csv" => ("text/csv", Some(SHEET_TYPE)),
        "xlsx" => (office(SHEET_TYPE), Some(SHEET_TYPE)),
        "pptx" => (office(SLIDES_TYPE), Some(SLIDES_TYPE)),
        "png" => ("image/png", None),
        "jpg" | "jpeg" => ("image/jpeg", None),
        "json" => ("application/json", None),
        "zip" => ("application/zip", None),
        _ => return None,
    })
}

fn ending(name: &str) -> Option<(&str, String)> {
    let (stem, ending) = name.rsplit_once('.')?;
    (!ending.is_empty() && ending.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| (stem, ending.to_ascii_lowercase()))
}

fn create(
    api: &Api,
    metadata: &Value,
    done: &str,
    folder: Option<Folder>,
) -> Result<Written, String> {
    let url = address(&api.host.ends.drive, "/files", &[("fields", FILE_FIELDS)])?;
    let answer = api.send(
        Service::Drive,
        "POST",
        &url,
        &Body::Json(metadata.clone()),
        None,
    )?;
    let file: DriveFile = read(answer)?;
    Ok(Written {
        account: api.email.clone(),
        file: summarize(&file),
        done: done.to_owned(),
        folder,
    })
}

pub fn upload(
    api: &Api,
    name: &str,
    bytes: &[u8],
    folder: Option<&str>,
    convert: bool,
) -> Result<Written, String> {
    if bytes.len() as u64 > UPLOAD_MAX {
        return Err("Upload takes files up to 0.6 MB.".to_owned());
    }
    let known = ending(name).and_then(|(_, ending)| upload_type(&ending));
    let converted = known.and_then(|(_, to)| to);
    if convert && converted.is_none() {
        return Err(
            "Only .docx, .txt, .md, .html (to a Doc), .csv, .xlsx (to a Sheet) and .pptx convert."
                .to_owned(),
        );
    }
    let folder = folder
        .map(|folder| resolve_folder(api, folder, false))
        .transpose()?;
    let shown = match ending(name) {
        Some((stem, _)) if convert => stem,
        _ => name,
    };
    let mut metadata = json!({"name": shown});
    if let (true, Some(to)) = (convert, converted) {
        metadata["mimeType"] = json!(to);
    }
    if let Some(folder) = &folder {
        metadata["parents"] = json!([folder.id]);
    }
    let content = known.map_or("application/octet-stream", |(kind, _)| kind);
    let file = import(api, &metadata, content, bytes)?;
    Ok(Written {
        account: api.email.clone(),
        file: summarize(&file),
        done: if convert {
            "Uploaded and converted"
        } else {
            "Uploaded"
        }
        .to_owned(),
        folder,
    })
}

/// A new file from bytes, in one request.
pub fn import(
    api: &Api,
    metadata: &Value,
    content: &str,
    bytes: &[u8],
) -> Result<DriveFile, String> {
    let url = address(
        &api.host.ends.upload,
        "/files",
        &[("uploadType", "multipart"), ("fields", FILE_FIELDS)],
    )?;
    let body = multipart(metadata, content, bytes)?;
    read(api.send(Service::Drive, "POST", &url, &body, None)?)
}

pub fn make_folder(api: &Api, name: &str, parent: Option<&str>) -> Result<Written, String> {
    let parent = parent
        .map(|parent| resolve_folder(api, parent, false))
        .transpose()?;
    let mut metadata = json!({"name": name, "mimeType": FOLDER_TYPE});
    if let Some(parent) = &parent {
        metadata["parents"] = json!([parent.id]);
    }
    create(api, &metadata, "Made folder", parent)
}

pub fn move_file(api: &Api, given: &str, folder: &str) -> Result<Written, String> {
    let file = get_file(api, &require_id(given, "file")?, &[])?;
    let folder = resolve_folder(api, folder, false)?;
    let from: Vec<&str> = file
        .parents
        .iter()
        .filter(|parent| **parent != folder.id)
        .map(String::as_str)
        .collect();
    let from = from.join(",");
    let mut query = vec![("addParents", folder.id.as_str())];
    if !from.is_empty() {
        query.push(("removeParents", &from));
    }
    query.push(("fields", FILE_FIELDS));
    let url = file_url(api, &file.id, "", &query)?;
    let answer = api.send(Service::Drive, "PATCH", &url, &Body::Json(json!({})), None)?;
    let moved: DriveFile = read(answer)?;
    Ok(Written {
        account: api.email.clone(),
        file: summarize(&moved),
        done: "Moved".to_owned(),
        folder: Some(folder),
    })
}

/// Who may do what with a shared file.
pub const ROLES: [(&str, &str); 3] = [
    ("reader", "view"),
    ("commenter", "comment"),
    ("writer", "edit"),
];

fn plain_address(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && email.len() <= 320
        && !domain.contains('@')
        && domain.split('.').count() > 1
        && domain.split('.').all(|label| !label.is_empty())
        && !email
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>(),;:\"[]\\".contains(c))
}

/// Give each of `people` the role, one request each; the failure of one says who it was already shared with.
pub fn share(
    api: &Api,
    given: &str,
    people: &[String],
    role: &str,
    notify: bool,
) -> Result<Written, String> {
    let Some((_, can)) = ROLES.iter().find(|(name, _)| *name == role) else {
        return Err("--role is reader, commenter or writer.".to_owned());
    };
    let people: Vec<String> = people
        .iter()
        .map(|email| email.trim().to_lowercase())
        .collect();
    if people.is_empty() || people.len() > 50 {
        return Err("--with takes 1 to 50 email addresses.".to_owned());
    }
    // All are checked before the first is shared with.
    if let Some(wrong) = people.iter().find(|email| !plain_address(email)) {
        return Err(format!(
            "\"{}\" isn't an email address. Nothing was shared.",
            short(wrong, 80)
        ));
    }
    let file = get_file(api, &require_id(given, "file")?, &[])?;
    let mut shared: Vec<&str> = Vec::new();
    for email in &people {
        let notified = notify.to_string();
        let url = file_url(
            api,
            &file.id,
            "/permissions",
            &[("sendNotificationEmail", &notified)],
        )?;
        let body = json!({"type": "user", "role": role, "emailAddress": email});
        if let Err(error) = api.send(Service::Drive, "POST", &url, &Body::Json(body), None) {
            let done = if shared.is_empty() {
                String::new()
            } else {
                format!("Shared with {}; ", shared.join(", "))
            };
            return Err(format!("{done}stopped at {email}: {error}"));
        }
        shared.push(email);
    }
    let mailed = if notify { "; Google emailed them" } else { "" };
    Ok(Written {
        account: api.email.clone(),
        file: summarize(&file),
        done: format!("{} can {can}{mailed}", shared.join(", ")),
        folder: None,
    })
}

/// Google's own files as the Office or image file a person would download: the type, and the ending.
fn export_of(mime: &str) -> Option<(&'static str, &'static str)> {
    Some(match mime {
        DOC_TYPE => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "docx",
        ),
        SHEET_TYPE => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "xlsx",
        ),
        SLIDES_TYPE => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "pptx",
        ),
        "application/vnd.google-apps.drawing" => ("image/png", "png"),
        _ => return None,
    })
}

fn export_url(api: &Api, id: &str, mime: &str) -> Result<String, String> {
    url::Url::parse_with_params(
        &format!(
            "{}/files/{}/export",
            api.host.ends.drive,
            sheets::encoded(id)
        ),
        [("mimeType", mime)],
    )
    .map(Into::into)
    .map_err(|error| error.to_string())
}

fn media_url(api: &Api, id: &str) -> Result<String, String> {
    file_url(api, id, "", &[("alt", "media")])
}

/// The file whose content is meant: for a shortcut, its target, one hop as Drive resolves it.
fn content_file(api: &Api, named: DriveRef) -> Result<(DriveFile, DriveRef), String> {
    let file = get_file(api, &named.id, &named.headers)?;
    let target = (file.mime_type == SHORTCUT_TYPE)
        .then_some(file.shortcut_details.as_ref())
        .flatten()
        .and_then(|shortcut| {
            Some(drive_ref(
                shortcut.target_id.clone()?,
                shortcut.target_resource_key.as_deref(),
            ))
        });
    let Some(target) = target else {
        return Ok((file, named));
    };
    Ok((get_file(api, &target.id, &target.headers)?, target))
}

/// A text upload with its own bytes; a byte order mark says which Unicode it is.
fn decoded(bytes: &[u8]) -> Result<String, String> {
    if bytes.starts_with(&[0xff, 0xfe, 0, 0]) || bytes.starts_with(&[0, 0, 0xfe, 0xff]) {
        return Err(
            "This text file uses UTF-32. Save it with --download, or convert it to UTF-8 to read it here."
                .to_owned(),
        );
    }
    let wide = |rest: &[u8], read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| read(pair))
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return Ok(wide(rest, u16::from_le_bytes));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return Ok(wide(rest, u16::from_be_bytes));
    }
    let rest = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    Ok(String::from_utf8_lossy(rest).into_owned())
}

/// The text of a PDF and how many pages it has, by `pdftotext` of poppler.
fn pdf_text(bytes: Vec<u8>) -> Result<(String, usize), String> {
    const UNREAD: &str =
        "orcxide couldn't read text from this PDF. Save it with --download instead.";
    let mut child = Command::new("pdftotext")
        .args(["-enc", "UTF-8", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| {
            "A PDF is read with pdftotext of poppler-utils, which is not installed. Save it with --download instead."
                .to_owned()
        })?;
    let mut stdin = child.stdin.take().ok_or(UNREAD)?;
    // Written beside the reading, so that neither side waits for the other with a full pipe.
    let writer = std::thread::spawn(move || stdin.write_all(&bytes));
    let done = child.wait_with_output().map_err(|_| UNREAD)?;
    let written = writer.join();
    if !done.status.success() || written.is_err() {
        return Err(UNREAD.to_owned());
    }
    let text = String::from_utf8_lossy(&done.stdout);
    let pages = text.matches('\u{c}').count().max(1);
    Ok((text.replace('\u{c}', "\n"), pages))
}

/// Whether a type is one of text: `text/…`, a few of `application/…`, and those with `+json` or `+xml`.
fn textual(mime: &str) -> bool {
    let starts = [
        "text/",
        "application/json",
        "application/xml",
        "application/x-yaml",
        "application/yaml",
        "application/javascript",
        "application/x-sh",
        "application/sql",
    ];
    let lower = mime.to_ascii_lowercase();
    let essence = lower.split(';').next().unwrap_or_default().trim();
    starts.iter().any(|start| mime.starts_with(start))
        || essence.ends_with("+json")
        || essence.ends_with("+xml")
}

const fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn file_text(api: &Api, file: &DriveFile, named: &DriveRef) -> Result<(String, String), String> {
    let bytes = |url: String| api.bytes_with(Service::Drive, &url, READ_MAX, &named.headers);
    let exported =
        |url: String| Ok::<_, String>(String::from_utf8_lossy(&bytes(url)?).into_owned());
    match file.mime_type.as_str() {
        DOC_TYPE => Ok((
            exported(export_url(api, &file.id, "text/markdown")?)?,
            "Doc as Markdown".to_owned(),
        )),
        SHEET_TYPE => {
            let tabs = sheets::all_tabs(api, &file.id)?;
            let count = tabs.len();
            let text: Vec<String> = tabs
                .iter()
                .map(|tab| {
                    let table = if tab.values.is_empty() {
                        "(empty)".to_owned()
                    } else {
                        let origin = sheets::split_a1(&tab.range);
                        sheets::table(&tab.values, origin.row, origin.column)
                    };
                    format!("## {}\n{table}", tab.title)
                })
                .collect();
            Ok((
                text.join("\n\n"),
                format!("spreadsheet, {count} tab{}", plural(count)),
            ))
        }
        SLIDES_TYPE => Ok((
            exported(export_url(api, &file.id, "text/plain")?)?,
            "slides as text".to_owned(),
        )),
        "application/pdf" => {
            let (text, pages) = pdf_text(bytes(media_url(api, &file.id)?)?)?;
            Ok((text, format!("PDF text, {pages} page{}", plural(pages))))
        }
        mime if textual(mime) => Ok((
            decoded(&bytes(media_url(api, &file.id)?)?)?,
            mime.to_owned(),
        )),
        FOLDER_TYPE => {
            Err("That is a folder. `orcxide drive list <folder>` shows what is in it.".to_owned())
        }
        mime => {
            let again = named
                .link
                .as_ref()
                .map_or_else(|| file.id.clone(), |link| format!("\"{link}\""));
            Err(format!(
                "orcxide can't show a {mime} file as text. Save it with `orcxide drive read {again} --download`."
            ))
        }
    }
}

/// One page of a long text: what it holds, where it begins and ends, and how long the whole is. Places are counted in
/// UTF-16 units, as Orca counts them.
#[derive(Debug, PartialEq, Eq)]
pub struct TextPage {
    pub body: String,
    pub from: usize,
    pub to: usize,
    pub total: usize,
}

impl TextPage {
    pub fn next(&self) -> Option<usize> {
        (self.to < self.total).then_some(self.to)
    }
}

/// The page from the first whole character at `offset`.
pub fn page_of(text: &str, offset: usize) -> TextPage {
    let total: usize = text.chars().map(char::len_utf16).sum();
    let mut at = 0;
    let mut from = total;
    let mut to = total;
    let mut body = String::new();
    for c in text.chars() {
        let width = c.len_utf16();
        if at >= offset {
            from = from.min(at);
            if at + width - from > PAGE_CHARS {
                to = at;
                break;
            }
            body.push(c);
        }
        at += width;
    }
    TextPage {
        body,
        from,
        to,
        total,
    }
}

#[derive(Debug, Serialize)]
pub struct Part {
    pub from: usize,
    pub to: usize,
    pub of: usize,
}

/// The part of a long text that a page is, when it is not the whole of it.
pub fn part_of(page: &TextPage, offset: usize) -> Option<Part> {
    (page.next().is_some() || offset > 0).then_some(Part {
        from: page.from,
        to: page.to,
        of: page.total,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    pub account: String,
    pub file: Summary,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    pub source: String,
    #[serde(rename = "text")]
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Part>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

/// Any file as text where it can be one.
pub fn read_text(api: &Api, given: &str, offset: usize) -> Result<Text, String> {
    let (file, named) = content_file(api, require_ref(given)?)?;
    let (text, source) = file_text(api, &file, &named)?;
    let page = page_of(&text, offset);
    Ok(Text {
        account: api.email.clone(),
        file: summarize(&file),
        link: named.link,
        source,
        part: part_of(&page, offset),
        next_offset: page.next(),
        body: page.body,
    })
}

/// The bytes of a file to save, and the name it is saved under.
pub fn download(api: &Api, given: &str) -> Result<(Summary, String, Vec<u8>), String> {
    let (file, named) = content_file(api, require_ref(given)?)?;
    let exported = export_of(&file.mime_type);
    if exported.is_none() && file.mime_type.starts_with("application/vnd.google-apps.") {
        return Err(format!(
            "Google can't save a {} file as a download.",
            file.mime_type
        ));
    }
    let summary = summarize(&file);
    if summary.size.is_some_and(|size| size > DOWNLOAD_MAX) {
        return Err(format!(
            "{} is larger than 25 MB, more than orcxide hands an agent at once; open it in Google.",
            inline_name(&file.name)
        ));
    }
    let url = match exported {
        Some((mime, _)) => export_url(api, &file.id, mime)?,
        None => media_url(api, &file.id)?,
    };
    let bytes = api.bytes_with(Service::Drive, &url, DOWNLOAD_MAX, &named.headers)?;
    let name = match exported {
        Some((_, ending)) if !file.name.to_lowercase().ends_with(&format!(".{ending}")) => {
            format!("{}.{ending}", file.name)
        }
        _ => file.name.clone(),
    };
    Ok((summary, name, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_by_its_id_or_link_and_a_short_word_is_a_name() {
        let id = "1AbCdEfGhIjKlMnOpQrStUv";
        for given in [
            id.to_owned(),
            format!("https://docs.google.com/document/d/{id}/edit"),
            format!("https://docs.google.com/spreadsheets/u/1/d/{id}/edit#gid=3"),
            format!("https://drive.google.com/drive/folders/{id}?usp=sharing"),
            format!("https://drive.google.com/open?id={id}"),
            format!("https://drive.google.com/file/d/{id}/view\nnext"),
        ] {
            assert_eq!(id_of(&given), Ok(Some(id.to_owned())), "{given}");
        }
        assert_eq!(id_of("Board decks"), Ok(None));
        id_of("https://docs.google.com/about").expect_err("no id");
        let keyed = require_ref(&format!(
            "https://drive.google.com/file/d/{id}/view?resourcekey=0-ab_c"
        ))
        .expect("a ref");
        assert_eq!(
            keyed.headers,
            [(
                "X-Goog-Drive-Resource-Keys".to_owned(),
                format!("{id}/0-ab_c")
            )]
        );
    }

    #[test]
    fn a_long_text_comes_in_pages_that_cut_no_character() {
        let text = format!("{}😀b", "a".repeat(PAGE_CHARS - 1));
        let first = page_of(&text, 0);
        assert_eq!((first.to, first.total), (PAGE_CHARS - 1, PAGE_CHARS + 2));
        let second = page_of(&text, first.to);
        assert_eq!(second.body, "😀b");
        assert_eq!(second.next(), None);
        // An offset inside a character starts at the one after it.
        assert_eq!(page_of(&text, PAGE_CHARS).body, "b");
        assert_eq!(page_of(&text, 99_999).body, "");
    }
}
