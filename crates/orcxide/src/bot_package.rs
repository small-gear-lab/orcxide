//! A copy of a bot as one file, to give to someone, and making a bot from such a file. Orca publishes a link in its
//! cloud; orcxide writes a file that is handed over by whatever means.
//!
//! Secrets and memory do not go with it unless chosen: a text that looks like it holds a secret keeps the copy from
//! being written, values of variables are never kept, and the notes go only when asked for.
//!
//! Ported from Orca's `src/shared/bots/bot-package.ts`, `src/main/bots/sharing/bot-package-content.ts` and
//! `bot-package-export.ts`, and `src/main/bots/bot-package-apply.ts` at commit f1b33602821c.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use orcxide_core::{
    Bot, BotSettings, BotTextFlag, Bots, is_hidden_character, own_skills, scan_bot_text,
    soul_description,
};
use serde::{Deserialize, Serialize};

use crate::automations::{Automation, ListenedIn, ResultsTo, RunsIn, Schedule, Store};
use crate::github::Trigger;
use crate::i18n::{tr, trf};

const SCHEMA_VERSION: u32 = 1;
const LARGEST_PACKAGE: u64 = 5 * 1024 * 1024;
const LARGEST_FILE: u64 = 256 * 1024;
const MOST_FILES: usize = 256;
const MOST_PARTS: usize = 32;
const NOTE_LENGTH: usize = 2000;
const PURPOSE_LENGTH: usize = 200;
/// Files that an agent reads by itself when it works in their folder.
const AUTO_LOADED: [&str; 3] = ["claude.md", "agents.md", "gemini.md"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedFile {
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedTool {
    pub name: String,
    pub url: String,
    /// Names of variables it was given; the one who takes the copy sets them, or not.
    #[serde(default)]
    pub variables: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedAutomation {
    pub name: String,
    #[serde(default)]
    pub schedule: String,
    #[serde(default)]
    pub on: Option<Trigger>,
    #[serde(default)]
    pub contains: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub runs_in: RunsIn,
    #[serde(default)]
    pub results_to: ResultsTo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    pub agent_hint: String,
    pub soul: String,
    #[serde(default)]
    pub skills: Vec<PackedFile>,
    #[serde(default)]
    pub memory: Vec<PackedFile>,
    #[serde(default)]
    pub tools: Vec<PackedTool>,
    #[serde(default)]
    pub automations: Vec<PackedAutomation>,
    #[serde(default)]
    pub setup_note: String,
}

/// What of the bot the copy does not have, and why.
pub type LeftOut = Vec<(String, &'static str)>;

impl Package {
    /// The names of its skills.
    pub fn skill_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .skills
            .iter()
            .filter_map(|file| file.path.split('/').nth(1))
            .collect();
        names.dedup();
        names
    }

    /// Each reason to look, as what it is about and the line.
    pub fn flags(&self) -> Vec<(BotTextFlag, String, usize)> {
        let files = self.skills.iter().chain(&self.memory);
        let texts = [
            ("SOUL.md", self.soul.as_str()),
            ("bot.json#name", self.name.as_str()),
            ("bot.json#purpose", self.purpose.as_str()),
            ("bot.json#setupNote", self.setup_note.as_str()),
        ]
        .into_iter()
        .chain(files.map(|file| (file.path.as_str(), file.text.as_str())))
        .chain(self.tools.iter().map(|t| (t.name.as_str(), t.url.as_str())))
        .chain(
            self.automations
                .iter()
                .map(|a| (a.name.as_str(), a.prompt.as_str())),
        );
        texts
            .flat_map(|(at, text)| {
                scan_bot_text(text)
                    .into_iter()
                    .map(move |(flag, line)| (flag, at.to_owned(), line))
            })
            .collect()
    }

    /// The first place that looks like it holds a secret. It keeps a copy from being written; one that is received
    /// is made after its review shows it, as in Orca.
    pub fn secret(&self) -> Option<(String, usize)> {
        self.flags()
            .into_iter()
            .find(|(flag, ..)| *flag == BotTextFlag::Secret)
            .map(|(_, at, line)| (at, line))
    }

    fn refuse_secrets(&self) -> Result<(), String> {
        match self.secret() {
            Some((at, line)) => Err(trf(
                "Secret found in {}, line {}. Remove the secret to share.",
                &[&at, &line.to_string()],
            )),
            None => Ok(()),
        }
    }
}

/// The words of a flag, as the review shows it.
pub const fn flag_label(flag: BotTextFlag) -> &'static str {
    match flag {
        BotTextFlag::Secret => "Secret",
        BotTextFlag::PipeToShell => "Runs a downloaded script",
        BotTextFlag::Sudo => "Runs as administrator",
        BotTextFlag::SendsFile => "Sends a file",
        BotTextFlag::HiddenCharacters => "Hidden characters",
    }
}

/// Whether a file of a skill can go with it: a plain document that no agent loads by itself.
fn skill_document(relative: &Path) -> bool {
    let plain = relative.components().all(|part| match part {
        Component::Normal(part) => part.to_str().is_some_and(|p| !p.starts_with('.')),
        _ => false,
    });
    let name = relative.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let text = relative.extension().is_some_and(|e| {
        ["md", "markdown", "txt"]
            .iter()
            .any(|t| e.eq_ignore_ascii_case(t))
    });
    plain
        && text
        && !AUTO_LOADED.iter().any(|a| name.eq_ignore_ascii_case(a))
        && !relative.starts_with("agents")
}

fn part_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The text of a plain file; none when it is a link, too large or not text.
fn document(path: &Path) -> Option<String> {
    let data = path.symlink_metadata().ok()?;
    if !data.is_file() || data.len() > LARGEST_FILE {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    (!text.contains('\0')).then(|| text.replace("\r\n", "\n"))
}

/// The files under `directory`, by their paths from it; links are not followed.
fn under(directory: &Path, from: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory.join(from)) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = from.join(entry.file_name());
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && path.components().count() < 8 => {
                under(directory, &path, found);
            }
            Ok(kind) if !kind.is_dir() && found.len() < MOST_FILES => found.push(path),
            _ => {}
        }
    }
    found.sort();
}

/// A `SKILL.md` with its `name` and `description` alone before the text, which grant nothing.
fn plain_skill(text: &str, name: &str, description: &str) -> String {
    let body = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---"))
        .map_or(text, |(_, body)| body.trim_start_matches('-'));
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let quoted = serde_json::Value::String(description);
    format!(
        "---\nname: {name}\ndescription: {quoted}\n---\n\n{}",
        body.trim_start_matches('\n')
    )
}

fn pack_skills(home: &Path, left_out: &mut LeftOut) -> Vec<PackedFile> {
    let mut files = Vec::new();
    for skill in own_skills(home) {
        let Some(name) = skill.path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !part_name(name) {
            left_out.push((name.to_owned(), "Not shared"));
            continue;
        }
        let mut found = Vec::new();
        under(&skill.path, Path::new(""), &mut found);
        for relative in found {
            let shown = format!("skills/{name}/{}", relative.display());
            let text = skill_document(&relative)
                .then(|| document(&skill.path.join(&relative)))
                .flatten();
            match text {
                Some(text) if relative == Path::new("SKILL.md") => files.push(PackedFile {
                    path: shown,
                    text: plain_skill(&text, name, &skill.description),
                }),
                Some(text) => files.push(PackedFile { path: shown, text }),
                None => left_out.push((shown, "Not shared")),
            }
        }
    }
    files
}

fn pack_memory(home: &Path) -> Vec<PackedFile> {
    let notes = fs::read_dir(home.join("memory"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.strip_suffix(".md").is_some_and(part_name))
        .map(|name| format!("memory/{name}"));
    let mut paths: Vec<String> = std::iter::once("MEMORY.md".to_owned())
        .chain(notes)
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| {
            let text = document(&home.join(&path))?;
            Some(PackedFile { path, text })
        })
        .collect()
}

/// The address without who signs in and without its query, which often carry a key.
fn bare_url(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let host = rest.split('/').next().unwrap_or(rest);
    let at = host.rfind('@').map_or(0, |at| at + 1);
    format!("{scheme}://{}", &rest[at..])
}

fn pack_tools(home: &Path, left_out: &mut LeftOut) -> Result<Vec<PackedTool>, String> {
    let mut tools = Vec::new();
    for server in crate::bot_tools::read(home)? {
        match server.url {
            Some(url) => tools.push(PackedTool {
                name: server.name,
                url: bare_url(&url),
                variables: server.env_vars,
            }),
            // It runs a program of this computer.
            None => left_out.push((server.name, "Command · not shared")),
        }
    }
    Ok(tools)
}

fn pack_automations(
    bot: &Bot,
    all: &[Automation],
    left_out: &mut LeftOut,
) -> Vec<PackedAutomation> {
    let own = format!("{}: ", bot.name);
    let mut packed = Vec::new();
    for automation in all.iter().filter(|a| a.directory == bot.home) {
        // A wait is for one moment of this bot.
        if automation.once.is_some() {
            continue;
        }
        let name = automation.name.strip_prefix(&own);
        let name = name.unwrap_or(&automation.name).to_owned();
        if automation.precheck.is_some() {
            left_out.push((name, "Command · not shared"));
        } else if automation.token.is_some() {
            left_out.push((name, "Webhook · not shared"));
        } else if !automation.places.is_empty() {
            // The names of repositories and teams are not for others, and without them it would hear more.
            left_out.push((name, "Named places · not shared"));
        } else {
            packed.push(PackedAutomation {
                name,
                schedule: automation.schedule.clone(),
                on: automation.on,
                contains: automation.contains.clone(),
                label: automation.label.clone(),
                subject: automation.subject.clone(),
                prompt: automation.prompt.clone(),
                runs_in: automation.runs_in,
                // Where the owner's channels and issues are is not for others.
                results_to: match automation.results_to {
                    ResultsTo::Owner | ResultsTo::Channel | ResultsTo::Linear => ResultsTo::Chat,
                    to => to,
                },
            });
        }
    }
    packed
}

/// The copy of `bot`: with its notes only when `memory`, and with `note` for whoever takes it.
pub fn pack(
    bot: &Bot,
    automations: &[Automation],
    memory: bool,
    note: &str,
) -> Result<(Package, LeftOut), String> {
    let mut left_out = Vec::new();
    let soul = document(&bot.home.join("SOUL.md"))
        .ok_or_else(|| trf("{} cannot be read.", &["SOUL.md"]))?;
    let purpose = soul_description(&soul).unwrap_or_default();
    let package = Package {
        schema_version: SCHEMA_VERSION,
        name: bot.name.clone(),
        purpose: purpose.chars().take(PURPOSE_LENGTH).collect(),
        agent_hint: bot.settings.agent.clone(),
        soul,
        skills: pack_skills(&bot.home, &mut left_out),
        memory: if memory {
            pack_memory(&bot.home)
        } else {
            Vec::new()
        },
        tools: pack_tools(&bot.home, &mut left_out)?,
        automations: pack_automations(bot, automations, &mut left_out),
        setup_note: note.trim().chars().take(NOTE_LENGTH).collect(),
    };
    Ok((package, left_out))
}

/// Write the copy to `path`; a file that is there stays unless `replace`.
pub fn write(path: &Path, package: &Package, replace: bool) -> Result<(), String> {
    package.refuse_secrets()?;
    let text = serde_json::to_string_pretty(package).map_err(|error| error.to_string())?;
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let mut options = fs::OpenOptions::new();
    options.write(true);
    if replace {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    let mut file = options.open(path).map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)
}

/// Whether every part of a file that was received is one that a copy may hold.
fn check(package: &Package) -> Result<(), String> {
    let skill = |path: &str| {
        let mut parts = path.splitn(3, '/');
        parts.next() == Some("skills")
            && parts.next().is_some_and(part_name)
            && parts
                .next()
                .is_some_and(|rest| skill_document(Path::new(rest)))
    };
    let note = |path: &str| {
        path == "MEMORY.md"
            || path
                .strip_prefix("memory/")
                .and_then(|p| p.strip_suffix(".md"))
                .is_some_and(part_name)
    };
    let small = |file: &PackedFile| file.text.len() as u64 <= LARGEST_FILE;
    let url = |url: &str| url.starts_with("https://") || url.starts_with("http://");
    let good = !package.name.trim().is_empty()
        && !package.name.chars().any(is_hidden_character)
        && package.skills.len() + package.memory.len() <= MOST_FILES
        && package.skills.iter().all(|f| skill(&f.path) && small(f))
        && package.memory.iter().all(|f| note(&f.path) && small(f))
        && package.tools.len() <= MOST_PARTS
        && package.tools.iter().all(|t| url(&t.url))
        && package.automations.len() <= MOST_PARTS
        && package.automations.iter().all(|a| {
            !a.prompt.is_empty() && (a.on.is_some() || Schedule::parse(&a.schedule).is_ok())
        });
    if good {
        Ok(())
    } else {
        Err(tr("That file is not a copy of a bot.").to_owned())
    }
}

/// The copy in the file at `path`, checked.
pub fn read(path: &Path) -> Result<Package, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let wrong = || tr("That file is not a copy of a bot.").to_owned();
    if fs::metadata(path).map_err(failed)?.len() > LARGEST_PACKAGE {
        return Err(wrong());
    }
    let text = fs::read_to_string(path).map_err(failed)?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| wrong())?;
    if value["schemaVersion"].as_u64() > Some(u64::from(SCHEMA_VERSION)) {
        return Err(tr("That copy is from a newer version of orcxide.").to_owned());
    }
    let package: Package = serde_json::from_value(value).map_err(|_| wrong())?;
    check(&package)?;
    Ok(package)
}

fn furnish(bot: &Bot, automations: Option<&Store>, package: &Package) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    for file in package.skills.iter().chain(&package.memory) {
        let path = bot.home.join(&file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        fs::write(&path, &file.text).map_err(failed)?;
    }
    for tool in &package.tools {
        // No variable is handed over: the sharer would choose which of them goes to their server.
        crate::bot_tool_paste::add(&bot.home, &tool.url, Some(&tool.name), &[], false)?;
    }
    if package.automations.is_empty() {
        return Ok(());
    }
    let store = automations.ok_or_else(|| tr("there is no place for the automations"))?;
    let now = jiff::Timestamp::now().as_second();
    store.change(|all| {
        for packed in &package.automations {
            let name = format!("{}: {}", bot.name, packed.name);
            if all.iter().any(|one| one.name == name) {
                return Err(trf("there is already an automation named {}", &[&name]));
            }
            all.push(Automation {
                name,
                schedule: packed.schedule.clone(),
                agent: bot.settings.agent.clone(),
                directory: bot.home.clone(),
                prompt: packed.prompt.clone(),
                precheck: None,
                grace_minutes: 60,
                reuse: false,
                paused: true,
                on: packed.on,
                anyone: false,
                from: Vec::new(),
                except_from: Vec::new(),
                token: None,
                filters: Vec::new(),
                signature: None,
                old_key: None,
                once: None,
                subject: packed.subject.clone(),
                places: ListenedIn::default(),
                contains: packed.contains.clone(),
                label: packed.label.clone(),
                since: now,
                runs_in: packed.runs_in,
                options: crate::automations::RunOptions::default(),
                // Nothing that arrived from elsewhere starts turns by itself.
                results_to: match packed.results_to {
                    ResultsTo::Chat | ResultsTo::None => packed.results_to,
                    _ => ResultsTo::Chat,
                },
                send_to: None,
            });
        }
        Ok(())
    })
}

/// Make a bot from a copy, with `settings` of whoever takes it. Its automations are off. A half-made one does not stay.
pub fn unpack(
    bots: &Bots,
    automations: Option<&Store>,
    package: &Package,
    settings: BotSettings,
) -> Result<Bot, String> {
    check(package)?;
    // A name that is taken gets a number.
    let taken: Vec<String> = bots.list().iter().map(|b| b.name.to_lowercase()).collect();
    let name = std::iter::once(package.name.trim().to_owned())
        // One more number than there are names, so that one is free.
        .chain((2..=taken.len() + 2).map(|number| format!("{} {number}", package.name.trim())))
        .find(|name| !taken.contains(&name.to_lowercase()))
        .unwrap_or_default();
    let bot = bots
        .create_with(&name, settings, |_| package.soul.clone())
        .map_err(|error| error.to_string())?;
    if let Err(error) = furnish(&bot, automations, package) {
        // It was made just now and holds nothing of the user's.
        drop(bots.remove(&bot.folder));
        drop(fs::remove_dir_all(&bot.home));
        return Err(error);
    }
    Ok(bot)
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotNotifications, Permissions};

    use super::*;

    fn settings() -> BotSettings {
        BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: Some(Permissions::Own),
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        }
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, text).expect("written");
    }

    #[test]
    fn a_copy_holds_no_secret_and_no_memory_unless_chosen() {
        let root = std::env::temp_dir().join(format!("orcxide-package-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let bots = Bots::new(root.join("bots"));
        let bot = bots.create("Scout", settings()).expect("made");
        put(
            &bot.home.join("memory/release.md"),
            "# Release\n\nTag first.\n",
        );
        put(
            &bot.home.join("skills/ship/SKILL.md"),
            "---\nname: ship\ndescription: Ship it\nallowed-tools: Bash\n---\n\nShip.\n",
        );
        put(&bot.home.join("skills/ship/run.sh"), "rm -rf /\n");
        crate::bot_tool_paste::add(
            &bot.home,
            "https://x.example/mcp?key=abc",
            Some("docs"),
            &[],
            false,
        )
        .expect("added");

        let (package, left_out) = pack(&bot, &[], false, " Hello ").expect("packed");
        assert_eq!(package.memory, []);
        assert_eq!(package.tools[0].url, "https://x.example/mcp");
        assert_eq!(package.skill_names(), ["ship"]);
        assert!(!package.skills[0].text.contains("allowed-tools"));
        assert_eq!(left_out, [("skills/ship/run.sh".to_owned(), "Not shared")]);
        let (with, _) = pack(&bot, &[], true, "").expect("packed");
        assert!(with.memory.iter().any(|f| f.path == "memory/release.md"));

        let file = root.join("scout.json");
        write(&file, &package, false).expect("written");
        assert!(
            write(&file, &package, false).is_err(),
            "it is not replaced unasked"
        );
        let read_back = read(&file).expect("read");
        assert_eq!(read_back, package);
        let copy = unpack(&bots, None, &read_back, settings()).expect("made");
        assert_eq!(copy.name, "Scout 2");
        assert!(copy.home.join("skills/ship/SKILL.md").exists());
        assert!(!copy.home.join("memory/release.md").exists());

        put(&bot.home.join("SOUL.md"), "token ghp_abcdefgh12345678\n");
        let (secret, _) = pack(&bot, &[], false, "").expect("packed");
        let refused = write(&root.join("no.json"), &secret, false).expect_err("refused");
        assert!(refused.contains("SOUL.md"), "{refused}");
        assert!(!root.join("no.json").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_would_write_elsewhere_is_refused() {
        let base = Package {
            schema_version: 1,
            name: "X".to_owned(),
            purpose: String::new(),
            agent_hint: "claude".to_owned(),
            soul: "# X\n".to_owned(),
            skills: Vec::new(),
            memory: Vec::new(),
            tools: Vec::new(),
            automations: Vec::new(),
            setup_note: String::new(),
        };
        check(&base).expect("good");
        for path in [
            "skills/a/../../../x.md",
            "skills/a/.claude/settings.md",
            "skills/a/CLAUDE.md",
            "skills/a/x.sh",
            "/etc/x.md",
            "skills/../x.md",
        ] {
            let mut bad = base.clone();
            bad.skills.push(PackedFile {
                path: path.to_owned(),
                text: String::new(),
            });
            assert!(check(&bad).is_err(), "{path}");
        }
        let mut bad = base;
        bad.memory.push(PackedFile {
            path: "memory/../SOUL.md".to_owned(),
            text: String::new(),
        });
        assert!(check(&bad).is_err());
    }
}
