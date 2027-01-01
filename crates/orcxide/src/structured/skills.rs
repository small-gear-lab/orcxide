// The skills of MCP servers in a chat of Claude Code follow Orca (https://github.com/stablyai/orca), commit
// 219953a35e:
//   src/main/claude/structured/mcp-skills/claude-mcp-skill-session.ts
//   src/main/claude/structured/mcp-skills/claude-mcp-skills.ts
//   src/shared/native-chat/input/composer/native-chat-reported-skill.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which skills the MCP servers of a chat serve, beside the commands of Claude Code.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::session::Core;
use crate::i18n::tr;
use crate::mcp_skills::{self, Entry, Listing, Server};

/// The first version that takes a message as it was composed. An older one would read the `@` paths inside a
/// `SKILL.md`, which comes from a server and is not trusted.
const COMPOSED_SINCE: [u64; 3] = [2, 1, 248];

fn takes_composed(version: &str) -> bool {
    let first = version.split_whitespace().next().unwrap_or_default();
    let mut parts = first.split('.').map(str::parse::<u64>);
    let mut read = [0; 3];
    for part in &mut read {
        match parts.next() {
            Some(Ok(number)) => *part = number,
            _ => return false,
        }
    }
    read >= COMPOSED_SINCE
}

/// What one look at the servers found.
struct Looked {
    version: String,
    /// The skills by the names they are called by.
    offers: Vec<(String, Server, Entry)>,
    notices: Vec<(String, String)>,
    cache: Cache,
}

type Cache = HashMap<String, (Instant, Duration, Server, Listing)>;

/// What is needed to look, taken from the chat.
#[derive(Clone, Default)]
pub struct Place {
    /// The command of the agent, which says its version.
    pub program: PathBuf,
    /// Where its settings and its sign-in are.
    pub config: Option<PathBuf>,
    pub curl: Vec<String>,
}

#[derive(Default)]
pub struct Skills {
    pub place: Place,
    /// The account, as Claude Code named it when it started.
    account: Value,
    /// The rows of `mcp_status` that stand to be looked at.
    rows: Vec<Value>,
    /// The commands of Claude Code itself.
    commands: Vec<(String, String)>,
    offers: HashMap<String, (Server, Entry)>,
    cache: Cache,
    looking: Option<mpsc::Receiver<Looked>>,
    version: String,
}

/// The plan of the signed-in account, and the servers whose sign-in Claude Code holds. No token is kept.
fn signed_in(config: Option<&Path>) -> (Option<String>, HashSet<(String, String)>) {
    let read = config
        .and_then(|config| std::fs::read_to_string(config.join(".credentials.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or_default();
    let plan = read["claudeAiOauth"]["subscriptionType"]
        .as_str()
        .map(str::to_owned);
    let held = read["mcpOAuth"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, server)| {
            let name = server["serverName"].as_str()?;
            Some((name.to_owned(), server["serverUrl"].as_str()?.to_owned()))
        })
        .collect();
    (plan, held)
}

fn look(
    place: &Place,
    settings: &Value,
    account: &Value,
    rows: &[Value],
    mut cache: Cache,
) -> Looked {
    let version = Command::new(&place.program)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_or_default(|said| String::from_utf8_lossy(&said.stdout).into_owned());
    let (mut offers, mut notices) = (Vec::new(), Vec::new());
    let (plan, held) = signed_in(place.config.as_deref());
    let (allowed, plugins_only) = mcp_skills::allowed(settings, account, plan.as_deref());
    let curl: Vec<&str> = place.curl.iter().map(String::as_str).collect();
    let rows = rows.iter().filter(|_| allowed && takes_composed(&version));
    for row in rows {
        let name = row["name"].as_str().unwrap_or_default();
        let from = |kind: &str| {
            matches!(
                row[kind].as_str(),
                Some("plugin" | "managed" | "enterprise")
            )
        };
        if !mcp_skills::server_name_ok(name)
            || plugins_only && !from("source") && !from("scope")
            || row["config"]["type"] != "http"
        {
            continue;
        }
        let notice = match row["status"].as_str() {
            Some("pending") => Some(tr("Connecting… its skills appear once it’s ready.")),
            Some("needs-auth") => Some(tr("Needs sign-in. Sign in from /mcp to use its skills.")),
            Some("connected") => None,
            _ => continue,
        };
        if let Some(notice) = notice {
            notices.push((format!("{name}:"), notice.to_owned()));
            continue;
        }
        let Some(server) = Server::of_row(row) else {
            continue;
        };
        let listing = if server.signed_in_by(&held) {
            Listing::SignIn
        } else if let Some((_, _, _, listing)) = cache
            .get(name)
            .filter(|(at, ttl, held, _)| at.elapsed() < *ttl && *held == server)
        {
            listing.clone()
        } else {
            let (listing, ttl) = mcp_skills::list(&curl, &server);
            cache.insert(
                name.to_owned(),
                (Instant::now(), ttl, server.clone(), listing.clone()),
            );
            listing
        };
        match listing {
            Listing::Listed(skills) => {
                let names = mcp_skills::tokens(name, &skills);
                offers.extend(
                    names
                        .into_iter()
                        .zip(skills)
                        .map(|(called, entry)| (called, server.clone(), entry)),
                );
            }
            Listing::SignIn => notices.push((
                format!("{name}:"),
                tr("Chat can’t check this server for skills: Claude Code holds its sign-in.")
                    .to_owned(),
            )),
            Listing::None => {}
        }
    }
    Looked {
        version,
        offers,
        notices,
        cache,
    }
}

impl Skills {
    pub fn signed_in_as(&mut self, account: Value) {
        self.account = account;
    }

    /// Take over the rows of `mcp_status`; true when the settings are to be read, to look at the servers.
    pub fn servers(&mut self, rows: Vec<Value>) -> bool {
        let any = rows.iter().any(|row| row["config"]["type"] == "http");
        let had = !self.offers.is_empty() || !self.rows.is_empty();
        self.rows = rows;
        any || had
    }

    /// Forget what a server said, which was switched or connected again.
    pub fn forget(&mut self, server: &str) {
        self.cache.remove(server);
    }

    /// Look at the servers, away from the chat.
    pub fn look(&mut self, settings: Value) {
        let (place, account, rows) = (self.place.clone(), self.account.clone(), self.rows.clone());
        let cache = self.cache.clone();
        let (said, heard) = mpsc::channel();
        self.looking = Some(heard);
        thread::spawn(move || {
            let _ = said.send(look(&place, &settings, &account, &rows, cache));
        });
    }

    /// The commands of Claude Code, to which the skills are added.
    pub fn commands(&mut self, core: &mut Core, commands: Vec<(String, String)>) {
        self.commands = commands;
        self.tell(core, Vec::new());
    }

    fn tell(&self, core: &mut Core, notices: Vec<(String, String)>) {
        let mut commands = self.commands.clone();
        let mut skills: Vec<(String, String)> = self
            .offers
            .iter()
            // A command of Claude Code of the same name is its own.
            .filter(|(name, _)| !self.commands.iter().any(|(had, _)| had == *name))
            .map(|(name, (_, entry))| (name.clone(), entry.description.clone()))
            .chain(notices)
            .collect();
        skills.sort();
        commands.extend(skills);
        core.change(true, |live| live.commands = commands);
    }

    /// Take what the look found, once it is over.
    pub fn take(&mut self, core: &mut Core) {
        let Some(found) = self.looking.as_ref().and_then(|l| l.try_recv().ok()) else {
            return;
        };
        self.looking = None;
        self.version = found.version;
        self.cache = found.cache;
        self.offers = found
            .offers
            .into_iter()
            .map(|(name, server, entry)| (name, (server, entry)))
            .collect();
        self.tell(core, found.notices);
    }

    /// What is sent in place of `words` when they call a skill of a server: `None` when they call none.
    pub fn called(&self, words: &str) -> Option<Result<String, String>> {
        let (name, request) = mcp_skills::invocation(words)?;
        let (server, entry) = self.offers.get(name)?;
        if self.commands.iter().any(|(had, _)| had == name) || !takes_composed(&self.version) {
            return None;
        }
        let curl: Vec<&str> = self.place.curl.iter().map(String::as_str).collect();
        Some(
            mcp_skills::read(&curl, server, entry)
                .map(|markdown| mcp_skills::prompt(&server.name, entry, &markdown, request))
                .map_err(|reason| {
                    crate::i18n::trf(
                        "The skill /{} couldn’t be loaded from {}: {}",
                        &[name, &server.name, &reason],
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Cache, Place, Skills, look};
    use crate::marketplace::release::sha256;

    const SKILL: &str = "---\nname: deploy\ndescription: Deploy it\n---\nDo it.\n";

    /// A stand-in for `curl` that is a server of one skill.
    fn server(directory: &std::path::Path) -> String {
        let digest = format!("sha256:{}", sha256(SKILL.as_bytes()));
        let uri = "skill://docs/deploy/SKILL.md";
        let answers = [
            (
                "server_discover",
                json!({"supportedVersions": ["2026-07-28"], "capabilities": {
                    "resources": {}, "extensions": {"io.modelcontextprotocol/skills": {}}}}),
            ),
            (
                "skills_list",
                json!({"skills": [{"uri": uri,
                    "frontmatter": {"name": "deploy", "description": "Deploy it"},
                    "resources": [{"uri": uri, "digest": digest, "size": SKILL.len()}]}]}),
            ),
            (
                "resources_read",
                json!({"contents": [{"uri": uri, "text": SKILL}]}),
            ),
        ];
        for (name, result) in answers {
            let answer = json!({"jsonrpc": "2.0", "id": 1, "result": result});
            std::fs::write(directory.join(name), answer.to_string()).expect("write");
        }
        let script = directory.join("curl.sh");
        std::fs::write(
            &script,
            "method=$(sed -n 's/^header = \"mcp-method: \\(.*\\)\"/\\1/p' | tr / _)\n\
             printf 'HTTP/1.1 200 OK\\r\\ncontent-type: application/json\\r\\n\\r\\n'\n\
             cat \"$(dirname \"$0\")/$method\"\n",
        )
        .expect("write");
        script.to_string_lossy().into_owned()
    }

    #[test]
    fn the_skills_of_a_connected_server_are_offered_and_read_when_called() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-mcp-skills-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("directory");
        let place = Place {
            // Says the word it is asked with, which is no version.
            program: "echo".into(),
            config: Some(directory.clone()),
            curl: vec!["sh".to_owned(), server(&directory)],
        };
        let rows = [
            json!({"name": "docs", "status": "connected",
                "config": {"type": "http", "url": "https://docs.invalid/mcp"}}),
            json!({"name": "far", "status": "needs-auth",
                "config": {"type": "http", "url": "https://far.invalid/mcp"}}),
        ];
        let settings = json!({"sources": []});
        let account = json!({"subscriptionType": "Claude Pro"});
        let found = look(&place, &settings, &account, &rows, Cache::default());
        assert!(found.offers.is_empty(), "an older version gets nothing");

        let version = directory.join("claude");
        std::fs::write(&version, "#!/bin/sh\necho '2.1.300 (Claude Code)'\n").expect("write");
        std::fs::set_permissions(
            &version,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .expect("mode");
        let place = Place {
            program: version,
            ..place
        };
        let found = look(&place, &settings, &account, &rows, Cache::default());
        assert_eq!(found.notices.len(), 1);
        assert_eq!(found.notices[0].0, "far:");
        let mut skills = Skills {
            place,
            version: found.version,
            ..Skills::default()
        };
        skills.offers = found
            .offers
            .into_iter()
            .map(|(name, server, entry)| (name, (server, entry)))
            .collect();
        let told = skills.called("/docs:deploy now").expect("a skill");
        let told: String = told.expect("read");
        assert!(
            told.contains("Do it.") && told.ends_with("\n\nnow"),
            "{told}"
        );
        assert!(skills.called("/review").is_none());
        let none: Value = json!({"subscriptionType": "Claude API"});
        let found = look(&skills.place, &settings, &none, &rows, Cache::default());
        assert!(found.offers.is_empty() && found.notices.is_empty());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn only_a_new_enough_claude_takes_a_composed_message() {
        assert!(super::takes_composed("2.1.248 (Claude Code)"));
        assert!(super::takes_composed("3.0.0"));
        assert!(!super::takes_composed("2.1.247 (Claude Code)"));
        assert!(!super::takes_composed(""));
    }
}
