// Which schema a JSON file is checked against and how one is downloaded follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/lib/editor/monaco/json-schema-cache.ts
//   src/renderer/src/lib/editor/monaco/json-schema-catalog.ts
//   src/renderer/src/lib/editor/monaco/json-manifest-schema.ts
//   src/renderer/src/lib/editor/monaco/json-schema-host-boundary.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
//! The check of a JSON file against its schema: the one its `$schema` names, or the one that the catalog of
//! `SchemaStore` has for its name. Schemas of the network are downloaded only while "Download JSON schemas" is on.

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::i18n::{tr, trf};

pub const CATALOG: &str = "https://www.schemastore.org/api/json/catalog.json";
const LARGEST: u64 = 2 * 1024 * 1024;
const KEPT_FOR: Duration = Duration::from_mins(10);
const MOST_KEPT: usize = 32;
const SECONDS: &str = "8";
/// The problems that are kept of one file.
const MOST_PROBLEMS: usize = 1000;
const DISABLED: &str = "Remote JSON schemas are disabled in Settings > General > Editor.";

/// What is wrong at a place of a file; line and column count from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub line: u32,
    pub column: u32,
    pub message: String,
}

type Fetched = Arc<OnceLock<Result<Arc<str>, String>>>;

/// The schemas that were downloaded, and what they are downloaded with.
pub struct Schemas {
    enabled: AtomicBool,
    curl: Mutex<PathBuf>,
    kept: Mutex<HashMap<String, (Instant, Fetched)>>,
}

impl Default for Schemas {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(true),
            // A test downloads nothing of the network.
            curl: Mutex::new(
                if cfg!(test) {
                    "/nonexistent/curl"
                } else {
                    "curl"
                }
                .into(),
            ),
            kept: Mutex::new(HashMap::new()),
        }
    }
}

/// Whether the host of a URL may be asked: not this machine or its network.
fn blocked(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let host = host.trim_end_matches('.');
    if host.is_empty()
        || host == "localhost"
        || [".localhost", ".local", ".internal"]
            .iter()
            .any(|end| host.ends_with(end))
        // Every address of IPv6, the one of this machine and the private ones among them.
        || host.starts_with('[')
        || host.contains(':')
    {
        return true;
    }
    // A number that stands for an address, as `2130706433` or `0x7f000001`.
    let hex = host
        .strip_prefix("0x")
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit()));
    if hex || host.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    let digits =
        |part: &&str| (1..=3).contains(&part.len()) && part.chars().all(|c| c.is_ascii_digit());
    if parts.len() != 4 || !parts.iter().all(digits) {
        return false;
    }
    let numbers: Vec<u16> = parts.iter().filter_map(|part| part.parse().ok()).collect();
    let (a, b) = (numbers[0], numbers[1]);
    numbers.iter().all(|&n| n <= 255)
        && (matches!(a, 0 | 10 | 127)
            || (a == 100 && (64..=127).contains(&b))
            || (a == 169 && b == 254)
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 168)
            || a >= 224)
}

/// The URL that is asked for `uri`: of HTTPS alone, with no name and password, and of a host of the network.
///
/// # Errors
///
/// What is against it.
pub fn safe_url(uri: &str) -> Result<String, String> {
    let (scheme, rest) = uri
        .split_once("://")
        .ok_or_else(|| tr("Invalid remote JSON schema URL").to_owned())?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(end);
    if authority.contains('@') {
        return Err(tr("JSON schema URL must not contain credentials").to_owned());
    }
    let host = if authority.starts_with('[') {
        authority
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" => {}
        "http" => {
            let upgraded = [
                "json-schema.org",
                "www.json-schema.org",
                "json.schemastore.org",
                "www.schemastore.org",
            ];
            if !upgraded.contains(&host.to_ascii_lowercase().as_str()) {
                return Err(tr("Remote JSON schemas must use HTTPS").to_owned());
            }
        }
        _ => return Err(tr("Unsupported remote JSON schema URI").to_owned()),
    }
    if uri.chars().any(|c| c.is_control() || c == ' ') {
        return Err(tr("Invalid remote JSON schema URL").to_owned());
    }
    if blocked(host) || authority.contains('\\') {
        return Err(tr("Remote JSON schema host is not allowed").to_owned());
    }
    Ok(format!("https://{authority}{after}"))
}

fn download(curl: &Path, url: &str) -> Result<Arc<str>, String> {
    let failed = |error: std::io::Error| error.to_string();
    let mut child = Command::new(curl)
        .args(["-q", "--silent", "--fail", "--location", "--globoff"])
        .args([
            "--max-redirs",
            "5",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
        ])
        .args(["--connect-timeout", SECONDS, "--max-time", SECONDS])
        .args(["--max-filesize", &LARGEST.to_string()])
        // Where it ended up is said beside the body.
        .args(["--write-out", "%{stderr}%{url_effective}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut input) = child.stdin.take() {
        let config = format!("url = \"{}\"\n", crate::http::quoted(url));
        input.write_all(config.as_bytes()).map_err(failed)?;
    }
    let mut body = Vec::new();
    if let Some(output) = child.stdout.take() {
        output
            .take(LARGEST + 1)
            .read_to_end(&mut body)
            .map_err(failed)?;
    }
    if body.len() as u64 > LARGEST {
        let _ = child.kill();
        let _ = child.wait();
        return Err(tr("JSON schema exceeds the 2 MB limit").to_owned());
    }
    let done = child.wait_with_output().map_err(failed)?;
    if !done.status.success() {
        return Err(tr("JSON schema request failed").to_owned());
    }
    // A redirect is not to lead where the first URL could not.
    safe_url(String::from_utf8_lossy(&done.stderr).trim())?;
    let text = String::from_utf8(body).map_err(|error| error.to_string())?;
    let _: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    Ok(text.into())
}

impl Schemas {
    /// Turn downloads on or off; what was downloaded is forgotten when they are changed.
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.swap(enabled, Ordering::SeqCst) != enabled {
            self.kept().clear();
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Download with another program than `curl`.
    #[cfg(test)]
    pub fn set_curl(&self, curl: &Path) {
        curl.clone_into(&mut self.curl.lock().unwrap_or_else(PoisonError::into_inner));
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, Fetched)>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The text of the schema at `uri`, downloaded once for ten minutes. It waits for the network.
    ///
    /// # Errors
    ///
    /// When downloads are off, the URL is not one to ask, or the answer is not a schema.
    pub fn fetch(&self, uri: &str) -> Result<Arc<str>, String> {
        if !self.enabled() {
            return Err(tr(DISABLED).to_owned());
        }
        let url = safe_url(uri)?;
        let fetched = {
            let mut kept = self.kept();
            let now = Instant::now();
            kept.retain(|_, (at, _)| now.duration_since(*at) < KEPT_FOR);
            if kept.len() >= MOST_KEPT
                && !kept.contains_key(&url)
                && let Some(oldest) = kept
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(url, _)| url.clone())
            {
                kept.remove(&oldest);
            }
            kept.entry(url.clone())
                .or_insert_with(|| (now, Fetched::default()))
                .1
                .clone()
        };
        let curl = self
            .curl
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let answer = fetched.get_or_init(|| download(&curl, &url)).clone();
        // What failed is asked for again.
        if answer.is_err() {
            let mut kept = self.kept();
            if kept
                .get(&url)
                .is_some_and(|(_, held)| Arc::ptr_eq(held, &fetched))
            {
                kept.remove(&url);
            }
        }
        answer
    }

    /// The schema that the catalog has for `file`, whose JSON is `value`.
    pub fn of_catalog(&self, file: &Path, value: Option<&Value>) -> Option<String> {
        let catalog = parse_catalog(&self.fetch(CATALOG).ok()?)?;
        let path = file.to_string_lossy();
        let mut names = HashMap::new();
        let found = matching(&catalog, &path, &mut names);
        let manifest = file
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("manifest.json"));
        if manifest {
            of_manifest(value, found, &names, &path)
        } else {
            found
        }
    }
}

/// An entry of the catalog: its schema and the files it is of.
struct Entry {
    url: String,
    name: Option<String>,
    files: Vec<String>,
}

fn parse_catalog(text: &str) -> Option<Vec<Entry>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let entries = value.get("schemas")?.as_array()?;
    Some(
        entries
            .iter()
            .filter_map(|entry| {
                let url = entry.get("url")?.as_str()?;
                let files = entry.get("fileMatch")?.as_array()?;
                let files: Option<Vec<String>> = files
                    .iter()
                    .map(|file| file.as_str().map(str::to_owned))
                    .collect();
                (url.starts_with("https://") || url.starts_with("http://")).then_some(Entry {
                    url: url.to_owned(),
                    name: entry.get("name").and_then(Value::as_str).map(str::to_owned),
                    files: files?,
                })
            })
            .collect(),
    )
}

/// Whether `value` is what `pattern`, with `*` for anything, says.
fn matches_part(value: &str, pattern: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(last) = parts.next_back() else {
        return value == pattern;
    };
    if !value.starts_with(first) || !value.ends_with(last) {
        return false;
    }
    let (mut at, end) = (first.len(), value.len() - last.len());
    if at > end {
        return false;
    }
    parts.all(|part| {
        let found = value.get(at..end).and_then(|rest| rest.find(part));
        found.is_some_and(|found| {
            at += found + part.len();
            true
        })
    })
}

/// How closely a pattern of the catalog names the path of those `segments`, when it does.
fn score(segments: &[&str], pattern: &str) -> Option<usize> {
    let mut cleaned = pattern.trim().replace('\\', "/");
    if cleaned.contains(['?', '[', ']', '{', '}']) {
        return None;
    }
    while let Some(rest) = ["**/", "./", "/"]
        .iter()
        .find_map(|start| cleaned.strip_prefix(start))
    {
        cleaned = rest.to_owned();
    }
    if cleaned.is_empty() || cleaned.contains("**") {
        return None;
    }
    let cleaned = cleaned.to_lowercase();
    let parts: Vec<&str> = cleaned.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() || parts.len() > segments.len() {
        return None;
    }
    let tail = &segments[segments.len() - parts.len()..];
    if !tail
        .iter()
        .zip(&parts)
        .all(|(value, part)| matches_part(value, part))
    {
        return None;
    }
    let tier = match (parts.len() > 1, cleaned.contains('*')) {
        (true, true) => 2,
        (true, false) => 4,
        (false, true) => 1,
        (false, false) => 3,
    };
    Some(tier * 10_000 + cleaned.replace('*', "").len())
}

/// The schema whose pattern names `path` most closely; `names` gets the schemas that match, by their names.
fn matching(catalog: &[Entry], path: &str, names: &mut HashMap<String, String>) -> Option<String> {
    let path = path.replace('\\', "/").to_lowercase();
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut best: Option<(usize, &str)> = None;
    for entry in catalog {
        let patterns = || entry.files.iter().map(|file| file.trim());
        let excluded = patterns()
            .filter_map(|file| file.strip_prefix('!'))
            .any(|file| score(&segments, file).is_some());
        let found = patterns()
            .filter(|file| !file.starts_with('!'))
            .filter_map(|file| score(&segments, file))
            .max();
        let Some(found) = found.filter(|_| !excluded) else {
            continue;
        };
        if let Some(name) = &entry.name {
            names.insert(name.clone(), entry.url.clone());
        }
        if best.is_none_or(|(score, _)| found > score) {
            best = Some((found, &entry.url));
        }
    }
    best.map(|(_, url)| url.to_owned())
}

/// Several formats call their file `manifest.json`; its keys tell which it is.
fn of_manifest(
    value: Option<&Value>,
    fallback: Option<String>,
    schemas: &HashMap<String, String>,
    path: &str,
) -> Option<String> {
    let Some(object) = value.and_then(Value::as_object) else {
        return fallback;
    };
    let has = |key: &str| object.contains_key(key);
    let named = |name: &str| schemas.get(name).cloned();
    if has("sap.app") || has("sap.ui") || has("engines") {
        return fallback;
    }
    if has("manifest_version") {
        return named("WebExtensions").or(fallback);
    }
    if has("domain") {
        // The schema of the core forbids versions of one's own, which custom components have.
        let parts: Vec<&str> = path.split('/').collect();
        let custom = parts.len() >= 3 && parts[parts.len() - 3] == "custom_components";
        return (!custom)
            .then(|| named("Home Assistant Integration Manifest").or(fallback))
            .flatten();
    }
    if has("start_url") && (has("short_name") || has("display")) {
        return named("Web App Manifest").or(fallback);
    }
    fallback
}

/// Reads what a schema refers to: of the network, and of this machine only for a schema of this machine.
struct Refers {
    schemas: Arc<Schemas>,
    from_network: bool,
}

impl jsonschema::Retrieve for Refers {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let uri = uri.as_str();
        if uri.starts_with("http://") || uri.starts_with("https://") {
            return Ok(serde_json::from_str(&self.schemas.fetch(uri)?)?);
        }
        match crate::workbench::file_of(uri) {
            Some(file) if !self.from_network => Ok(read(&file)?),
            _ => Err(tr("A JSON schema must be on the same host as the file that uses it").into()),
        }
    }
}

fn read(file: &Path) -> Result<Value, String> {
    let size = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
    if size > LARGEST {
        return Err(tr("JSON schema exceeds the 2 MB limit").to_owned());
    }
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// What is wrong with the JSON of `file` by its schema. It reads files and may wait for the network.
pub fn problems(schemas: &Arc<Schemas>, file: &Path, text: &str) -> Vec<Problem> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let named = value.get("$schema").and_then(Value::as_str);
    let at = |pointer: &str, message: String| {
        let (line, column) = place(text, pointer);
        Problem {
            line,
            column,
            message,
        }
    };
    let (address, from_network) = match named {
        Some(named) if named.starts_with("http://") || named.starts_with("https://") => {
            (named.to_owned(), true)
        }
        Some(named) if named.contains("://") && !named.starts_with("file://") => {
            return Vec::new();
        }
        Some(named) => {
            let path = named.strip_prefix("file://").unwrap_or(named);
            let path = file.parent().unwrap_or(file).join(path);
            let address = crate::browser::address::address(&path.to_string_lossy());
            (address, false)
        }
        None => match schemas.of_catalog(file, Some(&value)) {
            Some(found) => (found, true),
            None => return Vec::new(),
        },
    };
    let schema = if from_network {
        schemas
            .fetch(&address)
            .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
    } else {
        crate::workbench::file_of(&address)
            .ok_or_else(|| tr("not a file").to_owned())
            .and_then(|path| read(&path))
    };
    let validator = schema.and_then(|schema: Value| {
        jsonschema::options()
            .with_base_uri(address.clone())
            .with_retriever(Refers {
                schemas: schemas.clone(),
                from_network,
            })
            .build(&schema)
            .map_err(|error| error.to_string())
    });
    match validator {
        Ok(validator) => validator
            .iter_errors(&value)
            .take(MOST_PROBLEMS)
            .map(|error| at(error.instance_path().as_str(), error.to_string()))
            .collect(),
        Err(error) => vec![at(
            "/$schema",
            trf("Unable to load schema from '{}': {}", &[&address, &error]),
        )],
    }
}

/// The line and column, from 1, where the value at the JSON pointer `pointer` of `text` starts; those of the start of
/// the text when it is not there.
fn place(text: &str, pointer: &str) -> (u32, u32) {
    let at = offset(text, pointer).unwrap_or(0);
    let before = &text[..at];
    let line = before.matches('\n').count();
    let column = before[before.rfind('\n').map_or(0, |at| at + 1)..]
        .chars()
        .count();
    let count = |n: usize| u32::try_from(n + 1).unwrap_or(u32::MAX);
    (count(line), count(column))
}

/// The end of the string that starts at `from`.
const fn string_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 1,
            b'"' => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

fn after_space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// The end of the value that starts at `from`.
fn value_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    let mut depth = 0_usize;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at = string_end(bytes, at)?;
                if depth == 0 {
                    return Some(at);
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            b'}' | b']' | b',' if depth == 0 => return Some(at),
            _ => {}
        }
        at += 1;
    }
    Some(at)
}

/// Where the value at `pointer` starts in `text`, which is JSON.
fn offset(text: &str, pointer: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = after_space(bytes, 0);
    for part in pointer.split('/').skip(1) {
        let wanted = part.replace("~1", "/").replace("~0", "~");
        let object = match bytes.get(at)? {
            b'{' => true,
            b'[' => false,
            _ => return None,
        };
        at = after_space(bytes, at + 1);
        let mut number = 0;
        loop {
            let matched = if object {
                let end = string_end(bytes, at)?;
                let key: String = serde_json::from_str(text.get(at..end)?).ok()?;
                at = after_space(bytes, end);
                // Past the colon.
                at = after_space(bytes, at + 1);
                key == wanted
            } else {
                wanted.parse() == Ok(number)
            };
            if matched {
                break;
            }
            at = after_space(bytes, value_end(bytes, at)?);
            if *bytes.get(at)? != b',' {
                return None;
            }
            at = after_space(bytes, at + 1);
            number += 1;
        }
    }
    Some(at)
}

#[cfg(test)]
mod tests;
