//! The histories of Cline, Kimi, Kiro, Rovo Dev, jcode, Muse and `DeepSeek` Harness.
//!
//! What their records mean and where they are is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/cline/session-scanner-cline-parser.ts,
//! src/main/ai-vault/scanners/cline/session-scanner-cline-paths.ts,
//! src/main/ai-vault/scanners/kimi/session-scanner-kimi-parser.ts,
//! src/main/ai-vault/scanners/kimi/session-scanner-kimi-paths.ts,
//! src/main/ai-vault/scanners/kiro/session-scanner-kiro-parser.ts,
//! src/main/ai-vault/scanners/kiro/session-scanner-kiro-v3-parser.ts,
//! src/main/ai-vault/scanners/kiro/session-scanner-kiro-sources.ts,
//! src/main/ai-vault/scanners/session-scanner-graph-parsers.ts (Rovo Dev),
//! src/main/ai-vault/scanners/session-scanner-rovo-metadata.ts,
//! src/main/ai-vault/scanners/jcode/session-scanner-jcode-parser.ts,
//! src/main/ai-vault/scanners/muse/session-scanner-muse-parser.ts,
//! src/main/ai-vault/scanners/dsh/session-scanner-dsh-parser.ts,
//! src/main/dsh/dsh-session-transcript.ts and
//! src/shared/dsh-session-log.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::{Candidate, Reading, Roots, document, each_line, entries, said};

/// The newest format of the logs of `DeepSeek` Harness that is understood.
const DSH_VERSION: u64 = 4;

pub(super) fn find(roots: &Roots, found: &mut Vec<Candidate>) {
    for session in entries(&roots.cline) {
        let Some(name) = name_of(&session) else {
            continue;
        };
        let file = session.join(format!("{name}.json"));
        let messages = session.join(format!("{name}.messages.json"));
        found.extend(Candidate::of("cline", file, &[messages]));
    }
    kimi_sessions(&roots.kimi, found);
    kiro_sessions(&roots.kiro, found);
    for session in entries(&roots.rovo) {
        let context = session.join("session_context.json");
        found.extend(Candidate::of(
            "rovo",
            session.join("metadata.json"),
            &[context],
        ));
    }
    for file in entries(&roots.jcode) {
        // What is left out are the live journals and the backups.
        if name_of(&file).is_some_and(|n| n.starts_with("session_") && has_extension(n, "json")) {
            found.extend(Candidate::of("jcode", file, &[]));
        }
    }
    muse_sessions(&roots.muse, 4, found);
    for project in entries(&roots.dsh) {
        for session in entries(&project) {
            let newest = entries(&session)
                .into_iter()
                .filter_map(|file| Some((dsh_version(name_of(&file)?)?, file)))
                .max();
            if let Some((_, file)) = newest {
                found.extend(Candidate::of("dsh", file, &[]));
            }
        }
    }
}

fn name_of(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

fn has_extension(name: &str, extension: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e == extension)
}

/// The name of the directory that holds `file`: the id of many sessions.
fn holder(file: &Path) -> Option<String> {
    name_of(file.parent()?).map(str::to_owned)
}

fn field<'a>(value: &'a Value, names: &[&str]) -> Option<&'a str> {
    names
        .iter()
        .find_map(|name| value.get(name)?.as_str().filter(|s| !s.trim().is_empty()))
}

fn list<'a>(value: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn kimi_sessions(root: &Path, found: &mut Vec<Candidate>) {
    // Beside the sessions, it says where each ran.
    let index = root.parent().map(|home| home.join("session_index.jsonl"));
    for workspace in entries(root) {
        for session in entries(&workspace) {
            if !name_of(&session).is_some_and(|name| name.starts_with("session_")) {
                continue;
            }
            let wires: Vec<PathBuf> = entries(&session.join("agents"))
                .into_iter()
                .map(|agent| agent.join("wire.jsonl"))
                .collect();
            if let Some(mut candidate) = Candidate::of("kimi", session.join("state.json"), &wires) {
                candidate.watch(index.as_slice());
                found.push(candidate);
            }
        }
    }
}

pub(super) fn kimi(file: &Path, reading: &mut Reading) -> Option<()> {
    let state = document(file)?;
    reading.id = holder(file);
    reading.named = field(&state, &["title"]).map(str::to_owned);
    let session = file.parent()?;
    let main = state
        .get("agents")
        .and_then(Value::as_object)
        .and_then(|agents| {
            agents.iter().find(|(_, agent)| {
                agent.get("type").and_then(Value::as_str) == Some("main")
                    && agent.get("parentAgentId").is_none_or(Value::is_null)
            })
        })
        .map_or("main", |(id, _)| id.as_str());
    // The answer comes in pieces.
    let mut answer = String::new();
    let wire = session.join("agents").join(main).join("wire.jsonl");
    // A session may have no transcript yet.
    let _ = each_line(&wire, |line| {
        match line.get("type").and_then(Value::as_str) {
            Some("context.append_message") => {
                let Some(message) = line.get("message") else {
                    return;
                };
                // Reminders are put in as messages of the user too.
                if message.get("role").and_then(Value::as_str) == Some("user")
                    && message.pointer("/origin/kind").and_then(Value::as_str) == Some("user")
                {
                    reading.hear(
                        "user",
                        &said(message.get("content").unwrap_or(&Value::Null)),
                    );
                }
            }
            Some("context.append_loop_event") => {
                let kind = line.pointer("/event/type").and_then(Value::as_str);
                if kind == Some("content.part")
                    && line.pointer("/event/part/type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = line.pointer("/event/part/text").and_then(Value::as_str)
                {
                    answer.push_str(text);
                } else if kind == Some("step.end") {
                    reading.hear("assistant", &std::mem::take(&mut answer));
                }
            }
            _ => {}
        }
    });
    reading.hear("assistant", &answer);
    if reading.first.is_none() {
        reading.first = field(&state, &["lastPrompt"]).map(str::to_owned);
    }
    let index = session.ancestors().nth(3)?.join("session_index.jsonl");
    let id = reading.id.clone()?;
    let _ = each_line(&index, |line| {
        // A later line says where it was last resumed.
        if line.get("sessionId").and_then(Value::as_str) == Some(&id)
            && let Some(directory) = field(&line, &["workDir"])
        {
            reading.directory = Some(PathBuf::from(directory));
        }
    });
    Some(())
}

pub(super) fn cline(file: &Path, reading: &mut Reading) -> Option<()> {
    let metadata = document(file)?;
    reading.id = field(&metadata, &["session_id"])
        .map(str::to_owned)
        .or_else(|| holder(file));
    reading.directory = field(&metadata, &["cwd", "workspace_root"]).map(PathBuf::from);
    let messages = file.with_extension("messages.json");
    if let Some(messages) = document(&messages) {
        for message in list(&messages, "messages") {
            if let (Some(role @ ("user" | "assistant")), Some(content)) = (
                message.get("role").and_then(Value::as_str),
                message.get("content"),
            ) {
                reading.hear(role, &said(content));
            }
        }
    }
    if reading.first.is_none() {
        reading.first = field(&metadata, &["prompt"]).map(str::to_owned);
    }
    Some(())
}

/// Whether `name` is written as a UUID.
fn is_uuid(name: &str) -> bool {
    name.len() == 36
        && name.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn kiro_sessions(root: &Path, found: &mut Vec<Candidate>) {
    for file in entries(&root.join("cli")) {
        let uuid = name_of(&file)
            .and_then(|name| name.strip_suffix(".json"))
            .is_some_and(is_uuid);
        if uuid {
            let transcript = file.with_extension("jsonl");
            found.extend(Candidate::of("kiro", file, &[transcript]));
        }
    }
    // The newer form: `<hash of the workspace>/sess_<uuid>/session.json`.
    for workspace in entries(root) {
        let name = name_of(&workspace).unwrap_or_default();
        if name.eq_ignore_ascii_case("cli") || name.starts_with('.') || is_uuid(name) {
            continue;
        }
        for session in entries(&workspace) {
            let of_session = name_of(&session)
                .and_then(|name| name.strip_prefix("sess_"))
                .is_some_and(is_uuid);
            if of_session {
                let transcript = session.join("messages.jsonl");
                found.extend(Candidate::of(
                    "kiro",
                    session.join("session.json"),
                    &[transcript],
                ));
            }
        }
    }
}

pub(super) fn kiro(file: &Path, reading: &mut Reading) -> Option<()> {
    let metadata = document(file)?;
    // A child session is reached through its parent.
    if field(&metadata, &["parent_session_id", "parentSessionId"]).is_some() {
        return None;
    }
    reading.named = field(&metadata, &["title"]).map(str::to_owned);
    if name_of(file) == Some("session.json") {
        reading.id = holder(file);
        reading.directory = list(&metadata, "workspacePaths")
            .find_map(Value::as_str)
            .or_else(|| field(&metadata, &["cwd"]))
            .map(PathBuf::from);
        let _ = each_line(&file.with_file_name("messages.jsonl"), |line| {
            let Some(payload) = line.get("payload") else {
                return;
            };
            let content = payload.get("content").unwrap_or(&Value::Null);
            match payload.get("type").and_then(Value::as_str) {
                Some("user") => reading.hear("user", &said(content)),
                // Reasoning and summaries are not shown to the user.
                Some("assistant")
                    if payload.get("operationType").and_then(Value::as_str) == Some("Say") =>
                {
                    reading.hear("assistant", &said(content));
                }
                _ => {}
            }
        });
    } else {
        reading.directory = field(&metadata, &["cwd"]).map(PathBuf::from);
        let _ = each_line(&file.with_extension("jsonl"), |line| {
            let role = match line.get("kind").and_then(Value::as_str) {
                Some("Prompt") => "user",
                Some("AssistantMessage") => "assistant",
                _ => return,
            };
            let text: Vec<&str> = line
                .pointer("/data/content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|block| block.get("kind").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("data")?.as_str())
                .collect();
            reading.hear(role, &text.join(" "));
        });
    }
    Some(())
}

pub(super) fn rovo(file: &Path, reading: &mut Reading) -> Option<()> {
    let metadata = document(file)?;
    reading.id = holder(file);
    reading.named = field(&metadata, &["title", "name", "summary"]).map(str::to_owned);
    reading.directory = field(
        &metadata,
        &[
            "workspace_path",
            "workspacePath",
            "workspace",
            "cwd",
            "working_directory",
            "workingDirectory",
            "project_path",
            "projectPath",
        ],
    )
    .map(PathBuf::from);
    let Some(context) = document(&file.with_file_name("session_context.json")) else {
        return Some(());
    };
    for message in list(&context, "messages") {
        if let Some(role @ ("user" | "assistant")) = message.get("role").and_then(Value::as_str) {
            reading.hear(role, &said(message.get("content").unwrap_or(&Value::Null)));
        }
    }
    for entry in list(&context, "message_history") {
        let role = entry.get("role").and_then(Value::as_str).or_else(|| {
            match entry.get("kind")?.as_str()? {
                "request" => Some("user"),
                "response" => Some("assistant"),
                _ => None,
            }
        });
        let Some(role @ ("user" | "assistant")) = role else {
            continue;
        };
        let text: Vec<&str> = list(entry, "parts")
            .filter(|part| {
                let kind = part.get("part_kind").and_then(Value::as_str);
                kind == Some("text") || (role == "user" && kind == Some("user-prompt"))
            })
            .filter_map(|part| part.get("content").or_else(|| part.get("text"))?.as_str())
            .collect();
        reading.hear(role, &text.join(" "));
    }
    Some(())
}

pub(super) fn jcode(file: &Path, reading: &mut Reading) -> Option<()> {
    let session = document(file)?;
    reading.id = field(&session, &["id", "session_id"]).map(str::to_owned);
    reading.named = field(&session, &["custom_title", "title"]).map(str::to_owned);
    reading.directory = field(&session, &["working_dir", "working_directory"]).map(PathBuf::from);
    for message in list(&session, "messages") {
        let shown = message.get("display_role").and_then(Value::as_str);
        if matches!(shown, Some("system" | "background_task")) {
            continue;
        }
        let text = said(message.get("content").unwrap_or(&Value::Null));
        if let Some(role @ ("user" | "assistant")) = message.get("role").and_then(Value::as_str)
            && !text.starts_with("[Scheduled task]")
        {
            reading.hear(role, &text);
        }
    }
    Some(())
}

/// The `session.jsonl` files at most `depth` directories under `directory`.
fn muse_sessions(directory: &Path, depth: usize, found: &mut Vec<Candidate>) {
    for path in entries(directory) {
        if path.is_dir() {
            if depth > 0 {
                muse_sessions(&path, depth - 1, found);
            }
        } else if name_of(&path) == Some("session.jsonl") {
            found.extend(Candidate::of("muse", path, &[]));
        }
    }
}

/// What the user was last heard to say, while the records of Muse are read.
#[derive(Default)]
struct Intent {
    text: String,
    /// In milliseconds, when the record says it.
    at: Option<u64>,
}

pub(super) fn muse(file: &Path, reading: &mut Reading) -> Option<()> {
    reading.id = holder(file);
    let mut intent = Intent::default();
    each_line(file, |line| muse_record(&line, reading, &mut intent))
}

fn muse_record(record: &Value, reading: &mut Reading, intent: &mut Intent) {
    // Several records may be packed into one.
    if let Some(children) = record.get("children").and_then(Value::as_array) {
        for child in children {
            match child.get("record_json") {
                Some(Value::String(text)) => {
                    if let Ok(inner) = serde_json::from_str(text) {
                        muse_record(&inner, reading, intent);
                    }
                }
                Some(inner) => muse_record(inner, reading, intent),
                None => {}
            }
        }
        return;
    }
    let Some(payload) = record.get("payload") else {
        return;
    };
    // Times are in milliseconds or, when very large, in microseconds.
    let at = record.get("recorded_at").and_then(Value::as_u64).map(|at| {
        if at >= 100_000_000_000_000 {
            at / 1000
        } else {
            at
        }
    });
    let text_of = |blocks: Option<&Value>| {
        blocks?
            .as_array()?
            .iter()
            .find_map(|block| block.get("text")?.as_str())
            .map(str::to_owned)
    };
    let directory = |name| payload.get("record")?.get(name)?.as_str();
    match record.get("payload_type").and_then(Value::as_str) {
        Some("runtime.session.metadata") if reading.directory.is_none() => {
            reading.directory = directory("workspace_root").map(PathBuf::from);
        }
        Some("runtime.session.route_facts") if reading.directory.is_none() => {
            reading.directory = directory("cwd").map(PathBuf::from);
        }
        Some("runtime.user_intent.accepted") => {
            let text = text_of(payload.get("refill_blocks")).or_else(|| {
                list(payload, "model_messages").find_map(|message| text_of(message.get("content")))
            });
            if let Some(text) = text {
                reading.hear("user", &text);
                *intent = Intent { text, at };
            }
        }
        Some("runtime.session") => {
            let event = |name| payload.get("event")?.get(name)?.as_str();
            match event("kind") {
                // The run says the accepted prompt again.
                Some("started") => {
                    if let Some(prompt) = event("prompt") {
                        let again = intent.text == prompt
                            && intent
                                .at
                                .zip(at)
                                .is_some_and(|(a, b)| a.abs_diff(b) < 60_000);
                        if !again {
                            reading.hear("user", prompt);
                        }
                        *intent = Intent::default();
                    }
                }
                Some("assistant_message_committed") => {
                    if let Some(text) = event("text") {
                        reading.hear("assistant", text);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// The generation of a log `session(.vN).jsonl(.zstd)`, for choosing the newest.
fn dsh_version(name: &str) -> Option<(u64, bool)> {
    let (stem, compressed) = name
        .strip_suffix(".zstd")
        .map_or((name, false), |stem| (stem, true));
    let stem = stem.strip_prefix("session")?.strip_suffix(".jsonl")?;
    if stem.is_empty() {
        return Some((0, compressed));
    }
    Some((stem.strip_prefix(".v")?.parse().ok()?, compressed))
}

/// The text of a message, without the parts that hold the reasoning or the calls of tools.
fn dsh_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    let Some(blocks) = content.as_array() else {
        return said(content);
    };
    let text: Vec<&str> = blocks
        .iter()
        .filter(|block| {
            matches!(
                block.get("type").and_then(Value::as_str),
                Some("text" | "output_text" | "input_text")
            )
        })
        .filter_map(|block| block.get("text")?.as_str())
        .collect();
    text.join("\n")
}

pub(super) fn dsh(file: &Path, reading: &mut Reading) -> Option<()> {
    reading.id = holder(file);
    let mut header = false;
    let mut refused = false;
    let record = |line: Value| {
        let kind = line.get("type").and_then(Value::as_str);
        if kind == Some("session") {
            header = true;
            // A subagent is not a conversation of the user, a newer format is not understood.
            refused |= line.get("version").and_then(Value::as_u64).unwrap_or(0) > DSH_VERSION
                || line.get("origin").and_then(Value::as_str) == Some("subagent")
                || line
                    .get("delegationDepth")
                    .and_then(Value::as_u64)
                    .is_some_and(|depth| depth > 0);
            if let Some(id) = field(&line, &["id"]) {
                reading.id = Some(id.to_owned());
            }
            reading.directory = field(&line, &["cwd"]).map(PathBuf::from);
            return;
        }
        let Some(data) = line.get("data") else {
            return;
        };
        let source = data.pointer("/source/kind").and_then(Value::as_str);
        match kind {
            Some("session/title") => {
                if let Some(title) = field(data, &["title"]) {
                    if source != Some("fallback") {
                        reading.named = Some(title.to_owned());
                    } else if reading.first.is_none() {
                        reading.first = Some(title.to_owned());
                    }
                }
            }
            // Instructions and skills are put in as messages of the user too.
            Some("user/message") if source.is_none_or(|s| s == "user") => {
                reading.hear("user", &dsh_text(data.get("content")));
            }
            Some("assistant/message") => {
                reading.hear("assistant", &dsh_text(data.pointer("/message/content")));
            }
            _ => {}
        }
    };
    if file.extension().is_some_and(|e| e == "zstd") {
        zstd_lines(file, record)?;
    } else {
        each_line(file, record)?;
    }
    (header && !refused).then_some(())
}

/// The records of a compressed log, as the `zstd` of the machine unpacks it. A torn last frame keeps what came
/// before it.
fn zstd_lines(file: &Path, mut record: impl FnMut(Value)) -> Option<()> {
    let mut child = Command::new("zstd")
        .args(["--decompress", "--stdout", "--quiet", "--"])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let lines = BufReader::new(child.stdout.take()?);
    for line in lines.split(b'\n').map_while(Result::ok) {
        if let Ok(value) = serde_json::from_slice(&line) {
            record(value);
        }
    }
    let _ = child.wait();
    Some(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::testing::{Place, told};
    use super::super::{add_resume_arguments, resume_arguments};

    #[test]
    fn the_histories_of_cline_and_kimi_are_read() {
        let place = Place::new("cline-kimi");
        place.write(
            "cline/c-1/c-1.json",
            r#"{"session_id":"c-1","cwd":"/c","prompt":"from the manifest","started_at":"2026-01-01T00:00:00Z"}"#,
        );
        place.write(
            "cline/c-1/c-1.messages.json",
            r#"{"updated_at":"2026-01-01T00:00:00Z","messages":[{"role":"user","content":[{"type":"text","text":"Fold"}],"ts":1},{"role":"assistant","content":"Folded"}]}"#,
        );
        place.write("cline/c-1/other.json", "{}");
        let session = "kimi/sessions/w/session_k";
        place.write(
            &format!("{session}/state.json"),
            r#"{"lastPrompt":"later","agents":{"a0":{"type":"main","parentAgentId":null}}}"#,
        );
        place.write(
            &format!("{session}/agents/a0/wire.jsonl"),
            concat!(
                r#"{"type":"context.append_message","message":{"role":"user","origin":{"kind":"system"},"content":"a reminder"}}"#,
                "\n",
                r#"{"type":"context.append_message","message":{"role":"user","origin":{"kind":"user"},"content":[{"type":"text","text":"Weld"}]}}"#,
                "\n",
                r#"{"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"text","text":"Wel"}}}"#,
                "\n",
                r#"{"type":"context.append_loop_event","event":{"type":"content.part","part":{"type":"text","text":"ded"}}}"#,
                "\n",
                r#"{"type":"context.append_loop_event","event":{"type":"step.end"}}"#,
                "\n",
            ),
        );
        place.write(
            "kimi/session_index.jsonl",
            "{\"sessionId\":\"session_k\",\"workDir\":\"/old\"}\n{\"sessionId\":\"session_k\",\"workDir\":\"/k\"}\n",
        );
        let mut roots = place.roots();
        roots.kimi = place.path("kimi/sessions");
        let found = told(&roots);
        assert_eq!(
            found,
            [
                "cline c-1 [Fold] /c fold\nfolded",
                "kimi session_k [Weld] /k weld\nwelded",
            ]
        );
    }

    #[test]
    fn the_histories_of_kiro_are_read() {
        let place = Place::new("kiro");
        let uuid = "0123abcd-0000-4000-8000-000000000001";
        place.write(
            &format!("kiro/cli/{uuid}.json"),
            r#"{"cwd":"/two","created_at":"2026-01-01T00:00:00Z"}"#,
        );
        place.write(
            &format!("kiro/cli/{uuid}.jsonl"),
            concat!(
                r#"{"kind":"Prompt","data":{"content":[{"kind":"text","data":"Sand"}],"meta":{"timestamp":1}}}"#,
                "\n",
                r#"{"kind":"AssistantMessage","data":{"content":[{"kind":"toolUse","data":{"name":"read"}},{"kind":"text","data":"Sanded"}]}}"#,
                "\n",
            ),
        );
        let three = format!("kiro/abcd/sess_{uuid}");
        place.write(
            &format!("{three}/session.json"),
            r#"{"title":"Varnish it","workspacePaths":["/three"]}"#,
        );
        place.write(
            &format!("{three}/messages.jsonl"),
            concat!(
                r#"{"payload":{"type":"user","content":"Varnish"}}"#,
                "\n",
                r#"{"payload":{"type":"assistant","operationType":"Reasoning","content":"hmm"}}"#,
                "\n",
                r#"{"payload":{"type":"assistant","operationType":"Say","content":"Done"}}"#,
                "\n",
            ),
        );
        let child = "0123abcd-0000-4000-8000-000000000002";
        place.write(
            &format!("kiro/cli/{child}.json"),
            r#"{"title":"a child","parent_session_id":"x"}"#,
        );
        assert_eq!(
            told(&place.roots()),
            [
                format!("kiro {uuid} [Sand] /two sand\nsanded"),
                format!("kiro sess_{uuid} [Varnish it] /three varnish\ndone"),
            ]
        );
    }

    #[test]
    fn the_histories_of_rovo_jcode_and_muse_are_read() {
        let place = Place::new("rovo-jcode-muse");
        place.write("rovo/r-1/metadata.json", r#"{"workspace_path":"/r"}"#);
        place.write(
            "rovo/r-1/session_context.json",
            r#"{"message_history":[{"kind":"request","parts":[{"part_kind":"system-prompt","content":"rules"},{"part_kind":"user-prompt","content":"Glue"}]},{"kind":"response","parts":[{"part_kind":"text","content":"Glued"}]}]}"#,
        );
        place.write(
            "jcode/session_j.json",
            r#"{"id":"j-1","working_dir":"/j","messages":[{"role":"user","content":"[Scheduled task] tick"},{"role":"user","display_role":"system","content":"put in"},{"role":"user","content":[{"type":"text","text":"Saw"}]}]}"#,
        );
        place.write("jcode/journal.json", "{}");
        place.write(
            "muse/2026/m-1/session.jsonl",
            concat!(
                r#"{"payload_type":"runtime.session.metadata","payload":{"record":{"workspace_root":"/m"}}}"#,
                "\n",
                r#"{"payload_type":"runtime.user_intent.accepted","recorded_at":1800000000000,"payload":{"refill_blocks":[{"text":"Drill"}]}}"#,
                "\n",
                r#"{"payload_type":"runtime.session","recorded_at":1800000000001,"payload":{"event":{"kind":"started","prompt":"Drill"}}}"#,
                "\n",
                r#"{"children":[{"record_json":"{\"payload_type\":\"runtime.session\",\"payload\":{\"event\":{\"kind\":\"assistant_message_committed\",\"text\":\"Drilled\"}}}"}]}"#,
                "\n",
            ),
        );
        assert_eq!(
            told(&place.roots()),
            [
                "jcode j-1 [Saw] /j saw",
                "muse m-1 [Drill] /m drill\ndrilled",
                "rovo r-1 [Glue] /r glue\nglued",
            ]
        );
    }

    #[test]
    fn the_histories_of_dsh_are_read_compressed_or_not() {
        let place = Place::new("dsh");
        let log = |id: &str, prompt: &str| {
            format!(
                concat!(
                    r#"{{"type":"session","version":1,"id":"{id}","cwd":"/d","createdAt":1}}"#,
                    "\n",
                    r#"{{"type":"user/message","data":{{"source":{{"kind":"skill"}},"content":"put in"}}}}"#,
                    "\n",
                    r#"{{"type":"user/message","data":{{"content":[{{"type":"input_text","text":"{prompt}"}}]}}}}"#,
                    "\n",
                ),
                id = id,
                prompt = prompt
            )
        };
        place.write("dsh/p/a/session.jsonl", &log("d-old", "Old"));
        place.write("dsh/p/a/session.v1.jsonl", &log("d-1", "Plane"));
        place.write("dsh/p/b/session.jsonl", &log("d-2", "Chisel"));
        place.write(
            "dsh/p/c/session.jsonl",
            "{\"type\":\"session\",\"id\":\"s\",\"origin\":\"subagent\"}\n",
        );
        let packed = std::process::Command::new("zstd")
            .args(["--quiet", "--rm"])
            .arg(place.path("dsh/p/b/session.jsonl"))
            .status()
            .expect("zstd");
        assert!(packed.success());
        assert!(fs::exists(place.path("dsh/p/b/session.jsonl.zst")).expect("exists"));
        fs::rename(
            place.path("dsh/p/b/session.jsonl.zst"),
            place.path("dsh/p/b/session.jsonl.zstd"),
        )
        .expect("rename");
        assert_eq!(
            told(&place.roots()),
            ["dsh d-1 [Plane] /d plane", "dsh d-2 [Chisel] /d chisel"]
        );
    }

    #[test]
    fn each_of_these_is_resumed_in_its_own_words() {
        for (agent, words) in [
            ("cline", &["--id", "s"][..]),
            ("kimi", &["--session", "s"]),
            ("kiro", &["--resume-id", "s"]),
            ("rovo", &["--restore", "s"]),
            ("muse", &["resume", "s"]),
            ("jcode", &["--resume", "s"]),
        ] {
            assert_eq!(resume_arguments(agent, "s"), words, "{agent}");
        }
        // The directory it is started with would not go together with the session.
        let mut arguments = vec![".".to_owned()];
        add_resume_arguments(&mut arguments, "dsh", "s");
        assert_eq!(arguments, ["--backend=dsh", "--resume", "s"]);
    }
}
