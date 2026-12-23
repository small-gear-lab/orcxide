//! The histories of `OpenClaw`, Prime Agent and OMP, whose records are those of Pi.
//!
//! What their records mean and where they are is ported from Orca (<https://github.com/stablyai/orca>) at 825c89df:
//! src/main/ai-vault/scanners/session-scanner-graph-parsers.ts,
//! src/main/ai-vault/scanners/openclaw/openclaw-session-layout.ts,
//! src/main/ai-vault/scanners/omp/session-scanner-omp-title.ts,
//! src/main/ai-vault/scanners/omp/omp-session-root.ts,
//! src/main/ai-vault/discovery/agent-session-directories.ts and
//! src/shared/agent-launch/startup/omp-profile.ts.
//!
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Candidate, Reading, add, each_line, entries, said};

pub(super) fn find(
    openclaw: &[PathBuf],
    prime: &Path,
    omp: &[PathBuf],
    found: &mut Vec<Candidate>,
) {
    for state in openclaw {
        // Only the `sessions` directory of each agent: the others hold the histories of its tools.
        for agent in entries(&state.join("agents")) {
            add(found, "openclaw", &agent.join("sessions"), 0);
        }
    }
    add(found, "prime-agent", prime, 3);
    for directory in omp {
        add(found, "omp", directory, 1);
    }
}

pub(super) fn read(agent: &str, file: &Path, reading: &mut Reading) -> Option<()> {
    // Prime Agent and OMP take up a session by its file.
    let by_file = agent != "openclaw";
    if by_file {
        reading.id = file.to_str().map(str::to_owned);
    }
    // A name the user gave stays against one that was made up.
    let mut given = false;
    each_line(file, |line| {
        let field = |name| line.get(name).and_then(Value::as_str);
        let kind = field("type");
        if agent == "omp" {
            let name = match kind {
                Some("session_info") => field("name"),
                Some("session" | "title_change") => field("title"),
                Some("title") if line.get("v").and_then(Value::as_u64) == Some(1) => field("title"),
                _ => None,
            };
            let source = if kind == Some("session_info") {
                Some("user")
            } else {
                field("source").or_else(|| field("titleSource"))
            };
            if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
                match source {
                    Some("user") => {
                        reading.named = Some(name.to_owned());
                        given = true;
                    }
                    Some("auto") | None if !given => reading.named = Some(name.to_owned()),
                    _ => {}
                }
            }
        }
        match kind {
            Some("session") => {
                if let (false, Some(id)) = (by_file, field("id")) {
                    reading.id = Some(id.to_owned());
                }
                if let Some(directory) = field("cwd") {
                    reading.directory = Some(PathBuf::from(directory));
                }
            }
            Some("message") => {
                let message = line.get("message");
                let role = message.and_then(|m| m.get("role")?.as_str());
                if let (Some(role @ ("user" | "assistant")), Some(content)) =
                    (role, message.and_then(|m| m.get("content")))
                {
                    reading.hear(role, &said(content));
                }
            }
            _ => {}
        }
    })
}

/// The `--profile` of the transcript of a named profile of OMP: it is not taken from the path.
pub(super) fn omp_profile(transcript: &str) -> Option<&str> {
    let parts: Vec<&str> = transcript.split('/').collect();
    let at = parts.iter().rposition(|part| *part == "profiles")?;
    let name = *parts.get(at + 1)?;
    let after = &parts[at + 2..];
    // `<home>/profiles/<name>/agent/sessions/` or `$XDG_DATA_HOME/omp/profiles/<name>/sessions/`.
    let held = after.starts_with(&["agent", "sessions"])
        || (at > 0 && parts[at - 1] == "omp" && after.first() == Some(&"sessions"));
    (held && is_omp_profile(name)).then_some(name)
}

fn is_omp_profile(name: &str) -> bool {
    let plain =
        |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-');
    name != "default"
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(plain)
        && !name.ends_with('.')
}

/// Where OMP keeps sessions: that of `OMP_CODING_AGENT_DIR` alone, or the usual one and those of named profiles.
pub(super) fn omp_directories(
    home: &Path,
    variable: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<PathBuf> {
    if let Some(given) = variable("OMP_CODING_AGENT_DIR") {
        // It may name the sessions, the agent directory or that of OMP.
        return vec![match given.file_name().and_then(|n| n.to_str()) {
            Some("agent") => given.join("sessions"),
            Some(".omp") => given.join("agent/sessions"),
            _ => given,
        }];
    }
    let config = home.join(".omp");
    let data = variable("XDG_DATA_HOME").map(|data| data.join("omp"));
    let mut found = vec![config.join("agent/sessions")];
    found.extend(data.iter().map(|data| data.join("sessions")));
    for profile in entries(&config.join("profiles")) {
        found.push(profile.join("agent/sessions"));
    }
    if let Some(data) = &data {
        for profile in entries(&data.join("profiles")) {
            found.push(profile.join("sessions"));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::testing::{Place, told};
    use super::super::{add_resume_arguments, resume_arguments};
    use super::omp_directories;

    #[test]
    fn the_histories_of_openclaw_prime_agent_and_omp_are_read() {
        let place = Place::new("graphs");
        let records = |id: &str, prompt: &str| {
            format!(
                "{{\"type\":\"session\",\"id\":\"{id}\",\"cwd\":\"/g\"}}\n\
                 {{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"{prompt}\"}}}}\n"
            )
        };
        place.write(
            "openclaw/agents/main/sessions/a.jsonl",
            &records("claw-1", "Pinch"),
        );
        place.write("openclaw/agents/main/tools/b.jsonl", &records("t", "Tool"));
        place.write("prime-agent/x/p.jsonl", &records("p", "Hunt"));
        place.write(
            "omp/bucket/o.jsonl",
            &(records("o", "Dive")
                + "{\"type\":\"title\",\"v\":1,\"title\":\"Pearls\",\"source\":\"user\"}\n\
                   {\"type\":\"title_change\",\"title\":\"made up\",\"source\":\"auto\"}\n"),
        );
        // What a session made is not a session.
        place.write("omp/bucket/o/artifact.jsonl", &records("n", "Not one"));
        let prime = place.path("prime-agent/x/p.jsonl");
        let omp = place.path("omp/bucket/o.jsonl");
        assert_eq!(
            told(&place.roots()),
            [
                format!("omp {} [Pearls] /g dive", omp.display()),
                "openclaw claw-1 [Pinch] /g pinch".to_owned(),
                format!("prime-agent {} [Hunt] /g hunt", prime.display()),
            ]
        );
    }

    #[test]
    fn a_profile_of_omp_is_named_when_its_session_is_resumed() {
        let file = "/h/.omp/profiles/work/agent/sessions/b/o.jsonl";
        assert_eq!(
            resume_arguments("omp", file),
            ["--profile", "work", "--resume", file]
        );
        let shared = "/d/omp/profiles/home/sessions/o.jsonl";
        assert_eq!(resume_arguments("omp", shared)[1], "home");
        for plain in [
            "/h/.omp/agent/sessions/o.jsonl",
            "/w/profiles/x/o.jsonl",
            "/h/.omp/profiles/default/agent/sessions/o.jsonl",
        ] {
            assert_eq!(resume_arguments("omp", plain), ["--resume", plain]);
        }
        let mut arguments = vec!["--auto".to_owned()];
        add_resume_arguments(&mut arguments, "openclaw", "c");
        assert_eq!(arguments, ["--auto", "--resume", "c"]);
        let home = Path::new("/h");
        assert_eq!(
            omp_directories(home, |_| None),
            [home.join(".omp/agent/sessions")]
        );
        assert_eq!(
            omp_directories(home, |name| (name == "OMP_CODING_AGENT_DIR")
                .then(|| "/o/agent".into())),
            [Path::new("/o/agent/sessions")]
        );
    }
}
