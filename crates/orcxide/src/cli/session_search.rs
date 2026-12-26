// The flags and what is answered follow `orca search` of Orca (https://github.com/stablyai/orca), commit
// 9e2ada721b08:
//   src/cli/specs/search.ts
//   src/cli/session-search/search-command-arguments.ts
//   src/cli/session-search/agent-session-search-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide search` with the flags of `orca search`: the full text of all conversations. A bare `search TEXT`
//! stays the search of the files here, which orcxide had before.

use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use orcxide_core::{
    CONVERSATION_HITS_MOST, CONVERSATION_HITS_PAGE, ConversationHit, ConversationOrder,
    ConversationSought, Roots, conversations, resume_arguments, search_conversations,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// The flags that ask for the search of the history.
const FLAGS: [&str; 11] = [
    "--query",
    "--scope",
    "--fresh",
    "--limit",
    "--cursor",
    "--agent",
    "--path",
    "--since",
    "--sort",
    "--debug",
    "--index-status",
];

/// Whether the words after `search` are of this search.
pub fn asked(words: &[String]) -> bool {
    words.iter().any(|word| {
        let name = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
        FLAGS.contains(&name)
    })
}

#[derive(Debug, Default)]
struct Asked {
    sought: ConversationSought,
    limit: usize,
    cursor: Option<String>,
    status: bool,
}

fn parse(words: &[String]) -> Result<Asked, String> {
    let mut asked = Asked {
        limit: CONVERSATION_HITS_PAGE,
        ..Asked::default()
    };
    let mut query = None;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let Some(flag) = word.strip_prefix("--") else {
            if query.replace(word.clone()).is_some() {
                return Err("Quote a query of several words, or pass it as --query.".to_owned());
            }
            continue;
        };
        let (name, glued) = flag
            .split_once('=')
            .map_or((flag, None), |(name, value)| (name, Some(value.to_owned())));
        // Every search reads the histories anew, and says nothing of how it did.
        if matches!(name, "fresh" | "debug") {
            continue;
        }
        if name == "index-status" {
            asked.status = true;
            continue;
        }
        let value = glued
            .or_else(|| words.next().cloned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("--{name} needs a value."))?;
        match name {
            "query" => {
                if query.replace(value).is_some() {
                    return Err("Pass the query once.".to_owned());
                }
            }
            "scope" if matches!(value.as_str(), "conversation" | "all") => {}
            "scope" => return Err("--scope takes conversation or all.".to_owned()),
            "limit" => {
                asked.limit = value
                    .parse()
                    .ok()
                    .filter(|limit| (1..=CONVERSATION_HITS_MOST).contains(limit))
                    .ok_or_else(|| format!("--limit takes 1 to {CONVERSATION_HITS_MOST}."))?;
            }
            "cursor" => asked.cursor = Some(value),
            "agent" => asked.sought.agents.push(value),
            "path" => asked.sought.paths.push(PathBuf::from(value)),
            "since" => {
                let at: jiff::Timestamp = value.parse().map_err(|_| {
                    "--since takes an ISO 8601 time with an offset, such as 2026-08-01T00:00:00Z."
                        .to_owned()
                })?;
                asked.sought.since = Some(u64::try_from(at.as_second()).unwrap_or(0));
            }
            "sort" => {
                asked.sought.order = match value.as_str() {
                    "relevance" => ConversationOrder::Relevance,
                    "newest" => ConversationOrder::Newest,
                    _ => return Err("--sort takes relevance or newest.".to_owned()),
                };
            }
            _ => return Err(format!("Unknown flag --{name}.")),
        }
    }
    asked.sought.query = query.unwrap_or_default();
    if !asked.status && asked.sought.query.trim().is_empty() {
        return Err(
            "Missing a search query. Pass it as `orcxide search --query \"<query>\"`, or ask for the index report \
             with --index-status."
                .to_owned(),
        );
    }
    Ok(asked)
}

/// What a cursor belongs to: one query with its filters and order.
fn key(sought: &ConversationSought) -> String {
    let said = format!("{sought:?}");
    let digest = Sha256::digest(said.as_bytes());
    let first = digest.iter().take(6);
    let first = first.fold(0_u64, |number, byte| number << 8 | u64::from(*byte));
    format!("{first:012x}")
}

fn offset(asked: &Asked) -> Result<usize, String> {
    let Some(cursor) = &asked.cursor else {
        return Ok(0);
    };
    cursor
        .split_once('-')
        .filter(|(of, _)| *of == key(&asked.sought))
        .and_then(|(_, at)| at.parse().ok())
        .ok_or_else(|| {
            "The cursor is of another query. Run the search without --cursor to start from page 1."
                .to_owned()
        })
}

/// Words of a record are not to move the cursor of a terminal.
fn one_line(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn time(seconds: u64) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
        .map_or_else(|| "unknown time".to_owned(), |at| at.to_string())
}

fn resume(hit: &ConversationHit) -> String {
    let mut words = vec![hit.agent.to_owned()];
    words.extend(resume_arguments(hit.agent, &hit.id));
    words.join(" ")
}

fn as_value(hit: &ConversationHit) -> Value {
    json!({
        "agent": hit.agent,
        "sessionId": hit.id,
        "title": hit.title,
        "updatedAt": time(hit.modified),
        "cwd": hit.directory,
        "filePath": hit.file,
        "evidence": {"role": if hit.from_user { "user" } else { "assistant" }, "snippet": hit.snippet},
        "resumeCommand": resume(hit),
    })
}

fn envelope(result: &Value) -> String {
    format!(
        "{:#}",
        json!({"id": "local", "ok": true, "result": result, "_meta": {"runtimeId": null}})
    )
}

/// Search the conversations under `places` as `words` ask, and write the page to `out`.
pub fn run(
    places: &[Roots],
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let asked = parse(words)?;
    let written = |error: std::io::Error| error.to_string();
    if asked.status {
        let found: usize = places.iter().map(conversations).sum();
        let text = if as_json {
            envelope(
                &json!({"enabled": true, "phase": "ready", "filesIndexed": 0, "filesDue": found}),
            )
        } else {
            format!(
                "enabled: true\nphase: ready\nindex: none, each search reads all {found} conversation files"
            )
        };
        return writeln!(out, "{text}").map_err(written);
    }
    let began = Instant::now();
    let from = offset(&asked)?;
    let hits = search_conversations(places, &asked.sought);
    let total = hits.len();
    let page: Vec<ConversationHit> = hits.into_iter().skip(from).take(asked.limit).collect();
    let next = (from + page.len() < total)
        .then(|| format!("{}-{}", key(&asked.sought), from + page.len()));
    let took = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    if as_json {
        let result = json!({
            "kind": "results",
            "hits": page.iter().map(as_value).collect::<Vec<_>>(),
            "page": {"hasMore": next.is_some(), "cursor": next},
            "durationMs": took,
        });
        return writeln!(out, "{}", envelope(&result)).map_err(written);
    }
    if page.is_empty() {
        writeln!(out, "No sessions match this query.").map_err(written)?;
    }
    for hit in &page {
        let title = one_line(&hit.title);
        let title = if title.is_empty() {
            "(untitled)"
        } else {
            &title
        };
        let role = if hit.from_user { "user" } else { "assistant" };
        writeln!(
            out,
            "{}  {}  {title}\n    {role}: {}\n    resume: {}",
            hit.agent,
            time(hit.modified),
            one_line(&hit.snippet),
            one_line(&resume(hit)),
        )
        .map_err(written)?;
    }
    let results = if page.len() == 1 { "result" } else { "results" };
    writeln!(out, "\n{} {results} on this page, {took} ms.", page.len()).map_err(written)?;
    if let Some(next) = next {
        writeln!(out, "Next page: the same command with --cursor {next}").map_err(written)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use orcxide_core::Roots;

    use super::{asked, run};

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|&word| word.to_owned()).collect()
    }

    fn said(places: &[Roots], line: &[&str]) -> Result<String, String> {
        let mut out = Vec::new();
        run(places, &words(line), false, &mut out)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    #[test]
    fn the_whole_of_every_conversation_is_searched_and_paged() {
        let root = std::env::temp_dir().join(format!("orcxide-search-{}", std::process::id()));
        let project = root.join("claude/projects/p");
        fs::create_dir_all(&project).expect("directory");
        let line = |role: &str, text: &str, at: &str| {
            format!(
                r#"{{"type":"{role}","timestamp":"{at}","cwd":"/work/app","message":{{"role":"{role}","content":"{text}"}}}}"#
            ) + "\n"
        };
        // Far past what the list of sessions keeps of one.
        let mut long = line("user", "start the work", "2026-08-01T00:00:00Z");
        for _ in 0..600 {
            long += &line("assistant", "still working", "2026-08-01T00:00:01Z");
        }
        long += &line("user", "Kernel Panic at boot", "2026-08-01T00:00:02Z");
        fs::write(project.join("one.jsonl"), long).expect("session");
        fs::write(
            project.join("two.jsonl"),
            line(
                "user",
                "a panic in the kernel, kernel",
                "2026-08-02T00:00:00Z",
            ),
        )
        .expect("session");
        let places = [Roots::under(&root)];

        let all = said(&places, &["--query", "kernel panic"]).expect("results");
        assert!(all.contains("2 results"), "{all}");
        assert!(all.contains("user: Kernel Panic at boot"), "{all}");
        assert!(all.contains("claude --resume one"), "{all}");

        let first = said(&places, &["--query=kernel", "--limit", "1"]).expect("page");
        let cursor = first.split("--cursor ").nth(1).expect("cursor").trim();
        let second = said(
            &places,
            &["--query=kernel", "--limit", "1", "--cursor", cursor],
        )
        .expect("page");
        assert!(second.contains("1 result on") && !second.contains("Next page"));
        assert!(said(&places, &["--query=other", "--cursor", cursor]).is_err());

        for none in [
            &["--query", "kernel", "--agent", "codex"][..],
            &["--query", "kernel", "--path", "/elsewhere"],
            &["--query", "kernel absent"],
        ] {
            let found = said(&places, none).expect("results");
            assert!(found.contains("No sessions match"), "{none:?}: {found}");
        }
        assert!(
            said(&places, &["--index-status"])
                .expect("status")
                .contains("all 2")
        );
        assert!(said(&places, &["--query", "x", "--since", "yesterday"]).is_err());
        assert!(!asked(&words(&["TEXT"])));
        assert!(asked(&words(&["--query=x"])));
        let _ = fs::remove_dir_all(&root);
    }
}
