// The protocol of the artifact service, what is remembered of a published file and when it is created anew follow
// Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/artifacts/artifacts.ts
//   src/main/artifacts/artifact-cloud-config.ts
//   src/main/artifacts/artifact-cloud-request.ts
//   src/main/artifacts/artifact-publisher.ts
//   src/main/artifacts/artifact-cloud-service.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Sharing an HTML or Markdown file by a link, through a service that the user names.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The largest file that is published.
const LARGEST: u64 = 10 * 1024 * 1024;

/// The type under which a file is published, when it can be.
pub fn content_type(file: &Path) -> Option<&'static str> {
    let extension = file.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => Some("text/html"),
        "md" | "markdown" => Some("text/markdown"),
        _ => None,
    }
}

/// The address of a service: an origin, over HTTPS unless it is on this machine.
fn origin(url: &str) -> Result<&str, String> {
    let url = url.trim().trim_end_matches('/');
    let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (None, Some(rest)) => (false, rest),
        (None, None) => return Err("URL".to_owned()),
    };
    let host = rest.rsplit_once(':').map_or(rest, |(host, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            host
        } else {
            rest
        }
    });
    let plain = !host.is_empty()
        && !rest.contains(['/', '?', '#', '@', '"', '\\'])
        && !rest.chars().any(char::is_whitespace);
    let local = ["127.0.0.1", "localhost", "[::1]"].contains(&host);
    if plain && (secure || local) {
        Ok(url)
    } else {
        Err("URL".to_owned())
    }
}

/// What is kept of a published file: enough to change it and to take it back.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    slug: String,
    edit_token: String,
    share_url: String,
    /// Of a creation that got no answer, so that asking again does not publish twice.
    pending: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Records {
    /// By the address of the service, then by the file.
    services: BTreeMap<String, BTreeMap<PathBuf, Record>>,
}

/// What became of a publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Created,
    Updated,
}

/// The service and what was published through it.
#[derive(Debug, Clone)]
pub struct Sharing {
    url: String,
    /// The file with the token of the account, when the service wants one.
    token: PathBuf,
    records: PathBuf,
}

/// An answer: the status and what came with it.
struct Answer {
    status: u16,
    body: Value,
}

impl Sharing {
    pub fn new(url: &str, token: PathBuf, records: PathBuf) -> Result<Self, String> {
        Ok(Self {
            url: origin(url)?.to_owned(),
            token,
            records,
        })
    }

    fn records(&self) -> Records {
        fs::read(&self.records)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// The links of the files that are published at this service.
    pub fn links(&self) -> BTreeMap<PathBuf, String> {
        let mut records = self.records();
        records
            .services
            .remove(&self.url)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, record)| !record.share_url.is_empty())
            .map(|(file, record)| (file, record.share_url))
            .collect()
    }

    fn record(&self, file: &Path) -> Record {
        let mut records = self.records();
        records
            .services
            .remove(&self.url)
            .and_then(|mut files| files.remove(file))
            .unwrap_or_default()
    }

    /// Keep the record of a file, or forget it. Only its owner can read the edit tokens.
    fn keep(&self, file: &Path, record: Option<Record>) -> Result<(), String> {
        let mut records = self.records();
        let files = records.services.entry(self.url.clone()).or_default();
        match record {
            Some(record) => files.insert(file.to_path_buf(), record),
            None => files.remove(file),
        };
        let text = serde_json::to_vec_pretty(&records).map_err(|error| error.to_string())?;
        write_private(&self.records, &text).map_err(|error| error.to_string())
    }

    /// Send a request with curl. What is secret goes to it on standard input, not where others see it.
    fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Answer, String> {
        let token = fs::read_to_string(&self.token).unwrap_or_default();
        let mut config = String::new();
        let mut header = |name: &str, value: &str| {
            let value: String = value
                .chars()
                .filter(|c| !c.is_control() && !matches!(c, '"' | '\\'))
                .collect();
            // Writing into a string does not fail.
            let _ = writeln!(config, "header = \"{name}: {value}\"");
        };
        if !token.trim().is_empty() {
            header("authorization", &format!("Bearer {}", token.trim()));
        }
        for (name, value) in headers {
            header(name, value);
        }
        let sent = self.records.with_extension("request");
        let mut curl = Command::new("curl");
        curl.args(["--silent", "--show-error", "--max-time", "20"])
            .args(["--proto", "=http,https", "--request", method])
            .args(["--write-out", "\n%{http_code}", "--config", "-"]);
        if let Some(body) = body {
            write_private(&sent, body.to_string().as_bytes()).map_err(|e| e.to_string())?;
            curl.args([
                "--header",
                "content-type: application/json",
                "--data-binary",
            ])
            .arg(format!("@{}", sent.display()));
        }
        let answered = curl
            .arg(format!("{}/v1/artifacts{path}", self.url))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                if let Some(mut input) = child.stdin.take() {
                    input.write_all(config.as_bytes())?;
                }
                child.wait_with_output()
            });
        let _ = fs::remove_file(&sent);
        let done = answered.map_err(|error| format!("curl: {error}"))?;
        if !done.status.success() {
            return Err(String::from_utf8_lossy(&done.stderr).trim().to_owned());
        }
        let text = String::from_utf8_lossy(&done.stdout);
        let (body, status) = text.rsplit_once('\n').unwrap_or(("", &text));
        Ok(Answer {
            status: status.trim().parse().map_err(|_| "HTTP".to_owned())?,
            body: serde_json::from_str(body).unwrap_or(Value::Null),
        })
    }

    /// Publish the file, or replace what was published of it.
    pub fn publish(&self, file: &Path) -> Result<Change, String> {
        let content_type = content_type(file).ok_or("HTML / Markdown")?;
        let size = fs::metadata(file).map_err(|error| error.to_string())?.len();
        if size == 0 || size > LARGEST {
            return Err(format!("{size} B"));
        }
        let content = fs::read_to_string(file).map_err(|error| error.to_string())?;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let body = json!({ "content": content, "contentType": content_type, "fileName": name });
        let mut record = self.record(file);
        if !record.slug.is_empty() {
            let answer = self.request(
                "PUT",
                &format!("/{}", record.slug),
                &[("x-orca-edit-token", &record.edit_token)],
                Some(&body),
            )?;
            match answer.status {
                200 => return Ok(Change::Updated),
                // It is gone over there, so it is published anew.
                404 => record = Record::default(),
                status => return Err(format!("HTTP {status}")),
            }
        }
        let key = match record.pending.clone() {
            Some(key) => key,
            None => fs::read_to_string("/proc/sys/kernel/random/uuid")
                .map_err(|error| error.to_string())?
                .trim()
                .to_owned(),
        };
        record.pending = Some(key.clone());
        self.keep(file, Some(record))?;
        let answer = self.request("POST", "", &[("idempotency-key", &key)], Some(&body))?;
        let said = |pointer: &str| answer.body.pointer(pointer).and_then(Value::as_str);
        let created = (|| {
            let slug = said("/artifact/slug")?;
            // The slug becomes part of the address of later requests.
            let plain = slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
            Some(Record {
                slug: plain.then(|| slug.to_owned())?,
                edit_token: said("/editToken")?.to_owned(),
                share_url: said("/shareUrl")
                    .filter(|url| url.starts_with("https://") || url.starts_with("http://"))?
                    .to_owned(),
                pending: None,
            })
        })();
        match created.filter(|_| matches!(answer.status, 200 | 201)) {
            Some(record) => {
                self.keep(file, Some(record))?;
                Ok(Change::Created)
            }
            None => Err(format!("HTTP {}", answer.status)),
        }
    }

    /// Take the published file back.
    pub fn unshare(&self, file: &Path) -> Result<(), String> {
        let record = self.record(file);
        let answer = self.request(
            "DELETE",
            &format!("/{}", record.slug),
            &[("x-orca-edit-token", &record.edit_token)],
            None,
        )?;
        let gone = answer.status == 404
            && answer.body.get("code").and_then(Value::as_str) == Some("artifact_not_found");
        if matches!(answer.status, 200 | 204) || gone {
            self.keep(file, None)
        } else {
            Err(format!("HTTP {}", answer.status))
        }
    }
}

impl Sharing {
    /// The link of a file that is published, or nothing.
    pub fn link(&self, file: &Path) -> Option<String> {
        Some(self.record(file).share_url).filter(|url| !url.is_empty())
    }

    /// A page of the artifacts of the account that the token is of.
    pub fn list(&self, cursor: Option<&str>) -> Result<Value, String> {
        let mut query = String::new();
        if let Some(cursor) = cursor {
            query.push_str("?cursor=");
            for byte in cursor.bytes() {
                // Writing into a string does not fail.
                let _ = write!(query, "%{byte:02X}");
            }
        }
        let answer = self.request("GET", &query, &[], None)?;
        match answer.status {
            200 => Ok(answer.body),
            status => Err(format!("HTTP {status}")),
        }
    }

    /// Delete an artifact of the account, and forget the files that were published as it.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        if id.is_empty() || !id.chars().all(plain) {
            return Err(id.to_owned());
        }
        let answer = self.request("DELETE", &format!("/{id}"), &[], None)?;
        if !matches!(answer.status, 200 | 204) {
            return Err(format!("HTTP {}", answer.status));
        }
        let mut records = self.records();
        let files = records.services.remove(&self.url).unwrap_or_default();
        let published = files.into_iter().filter(|(_, record)| record.slug == id);
        for (file, _) in published {
            self.keep(&file, None)?;
        }
        Ok(())
    }
}

fn write_private(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)?;
    }
    let part = file.with_extension("part");
    let _ = fs::remove_file(&part);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&part)?
        .write_all(bytes)?;
    fs::rename(&part, file)
}

#[cfg(test)]
pub mod tests {
    use std::io::{BufRead as _, BufReader, Read as _};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::*;

    /// What a stand-in service was sent: the request line, its headers and its body.
    pub type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

    /// A service on this machine that keeps nothing: every artifact it is sent gets the slug `one`.
    pub fn service() -> (String, Seen) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let seen = Seen::default();
        let kept = Arc::clone(&seen);
        let shared = format!("{address}/a/one");
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(&stream);
                let mut head = Vec::new();
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|length| length > 2) {
                    head.push(line.trim_end().to_ascii_lowercase());
                    line.clear();
                }
                let length = head
                    .iter()
                    .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let request = head.first().cloned().unwrap_or_default();
                let (status, answer) = if request.starts_with("post ") {
                    (
                        "201 Created",
                        json!({ "artifact": { "slug": "one" }, "editToken": "edit", "shareUrl": shared })
                            .to_string(),
                    )
                } else if request.starts_with("delete ") {
                    ("204 No Content", String::new())
                } else if request.starts_with("get ") {
                    let artifact = json!({ "slug": "one", "title": "Listed",
                        "sourceContentType": "text/markdown", "byteSize": 6 });
                    let listed =
                        json!({ "artifacts": [{ "artifact": artifact, "shareUrl": shared }] });
                    ("200 OK", listed.to_string())
                } else {
                    ("200 OK", "{}".to_owned())
                };
                kept.lock().expect("seen").push((
                    request,
                    head.join("\n"),
                    String::from_utf8_lossy(&body).into_owned(),
                ));
                let _ = write!(
                    &stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        (address, seen)
    }

    #[test]
    fn only_an_origin_over_https_or_on_this_machine_is_a_service() {
        for good in ["https://share.example.com", "http://127.0.0.1:8080/"] {
            origin(good).expect(good);
        }
        for bad in [
            "",
            "http://share.example.com",
            "https://u@share.example.com",
            "https://share.example.com/path",
            "file:///tmp",
            "http://127.0.0.1.example.com",
        ] {
            origin(bad).expect_err(bad);
        }
    }

    #[test]
    fn a_file_is_published_updated_and_taken_back() {
        let root = crate::speech::tests::tempfile_directory("artifacts");
        let (url, seen) = service();
        fs::write(root.join("token"), "secret\n").expect("token");
        let sharing =
            Sharing::new(&url, root.join("token"), root.join("shares.json")).expect("service");
        let page = root.join("page.md");
        fs::write(&page, "# One\n").expect("page");
        assert_eq!(sharing.publish(&page), Ok(Change::Created));
        assert_eq!(sharing.links()[&page], format!("{url}/a/one"));
        fs::write(&page, "# Two\n").expect("page");
        assert_eq!(sharing.publish(&page), Ok(Change::Updated));
        sharing.unshare(&page).expect("taken back");
        assert!(sharing.links().is_empty());

        let seen = seen.lock().expect("seen");
        let lines: Vec<&str> = seen.iter().map(|(line, ..)| line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "post /v1/artifacts http/1.1",
                "put /v1/artifacts/one http/1.1",
                "delete /v1/artifacts/one http/1.1",
            ]
        );
        assert!(seen[0].1.contains("authorization: bearer secret"));
        assert!(seen[0].1.contains("idempotency-key: "));
        assert!(seen[1].1.contains("x-orca-edit-token: edit"));
        assert!(seen[1].2.contains("# Two"));
        drop(seen);
        sharing
            .publish(&root.join("token"))
            .expect_err("not a page");
        let _ = fs::remove_dir_all(root);
    }
}
