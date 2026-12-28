//! Bringing a bot over from another app: which bots `OpenClaw`, Hermes and `OpenBot` keep here, what of their files may
//! be read, and what the new bot is told. The new bot reads the old files itself; nothing of them is changed.
//!
//! Ported from Orca's `src/shared/bots/bot-import.ts`, `src/main/bots/bot-import-sources.ts`,
//! `src/cli/bots/bot-import-read-refusal.ts`, `bot-import.ts` and `redactBotText` of
//! `src/shared/bots/bot-text-scan.ts` at commit f1b33602821c. Copyright (c) 2026 Lovecast Inc. MIT License: see
//! licenses/orca-MIT.txt.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{BotTextFlag, scan_bot_text};

/// The words that the new bot reads before it looks at the old one.
pub const IMPORT_GUIDE: &str = include_str!("bot_import_guide.md");
/// Where the guide, the record of where a bot came from and what the old bot wrote back are, in its home.
pub const GUIDE_FILE: &str = "import/bot-import.md";
pub const FROM_FILE: &str = "import/from.json";
pub const REPLY_FILE: &str = "import/old-bot-reply.md";
/// The longest reply of an old bot that is kept, in characters.
pub const REPLY_MAX: usize = 200_000;
/// The message the owner pastes into an old bot whose files cannot be seen.
pub const EXPORT_PROMPT: &str = "I'm moving to another assistant and need a complete copy of your setup. Don't change, pause or delete anything. If you keep your setup in files (persona or soul, memory, user notes, skills, routines), save copies of those files, unchanged, into a folder in my Downloads called <your name>-export, then list what you saved. Write out in full in your reply anything that isn't in a file. Never include passwords, API keys, tokens or cookies.";
/// What stands where a line that looks like it holds a secret was.
pub const LEFT_OUT: &str = "[line left out: it looked like it held a secret]";

const MAX_BOTS_PER_APP: usize = 24;
const READ_MAX_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportApp {
    Openclaw,
    Hermes,
    Openbot,
    /// What an old bot exported for its owner.
    Export,
}

impl ImportApp {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Openclaw => "OpenClaw",
            Self::Hermes => "Hermes",
            Self::Openbot => "OpenBot",
            Self::Export => "another app",
        }
    }
}

/// Where a bot came from, as its home keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedFrom {
    pub app: ImportApp,
    /// The old bot's folder, or the export folder.
    pub path: PathBuf,
    /// The old bot's id in its app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Files that were given besides the folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
    /// The old bot's name.
    pub name: String,
    /// Whether what the old bot wrote back was saved in the home.
    #[serde(default)]
    pub reply: bool,
}

impl ImportedFrom {
    /// The first words to the new bot: setup becomes the import.
    #[must_use]
    pub fn kickoff(&self) -> String {
        let place = if self.app == ImportApp::Export {
            let mut said = format!("Its files are in {}", self.path.display());
            if !self.files.is_empty() {
                let files: Vec<String> = self
                    .files
                    .iter()
                    .map(|file| file.display().to_string())
                    .collect();
                said = format!("{said}, plus {}", files.join(", "));
            }
            if self.reply {
                format!("{said}. What it wrote back is in {REPLY_FILE} in your home.")
            } else {
                format!("{said}.")
            }
        } else {
            let agent = self.agent.as_ref().map(|agent| format!("\"{agent}\" "));
            let agent = agent.unwrap_or_default();
            format!("It is {agent}in {}.", self.path.display())
        };
        format!(
            "orcxide: you were just created. Start your first-run setup. Your owner made you to take over \"{}\" from \
             {}. {place}\n\nBring it over instead of the usual setup: read {GUIDE_FILE} in your home first.",
            self.name,
            self.app.label()
        )
    }

    /// Write what the first chat of the bot at `home` reads: the guide, this record, and `reply`, without its lines
    /// that look like secrets.
    ///
    /// # Errors
    ///
    /// When a file cannot be written.
    pub fn furnish(&mut self, home: &Path, reply: &str) -> io::Result<()> {
        fs::create_dir_all(home.join("import"))?;
        fs::write(home.join(GUIDE_FILE), IMPORT_GUIDE)?;
        let reply: String = reply.trim().chars().take(REPLY_MAX).collect();
        self.reply = !reply.is_empty();
        if self.reply {
            fs::write(home.join(REPLY_FILE), redact_import_text(&reply).0 + "\n")?;
        }
        fs::write(
            home.join(FROM_FILE),
            serde_json::to_string_pretty(self)? + "\n",
        )
    }

    /// Where the bot at `home` came from, when it was brought over.
    #[must_use]
    pub fn of_home(home: &Path) -> Option<Self> {
        serde_json::from_str(&fs::read_to_string(home.join(FROM_FILE)).ok()?).ok()
    }
}

/// A bot found in another app on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportCandidate {
    pub app: ImportApp,
    /// The old bot's id in its app.
    pub agent: String,
    pub name: String,
    pub folder: PathBuf,
}

/// "research-desk" is "Research desk".
#[must_use]
pub fn name_from_id(id: &str) -> String {
    let words = id.replace(['_', '-'], " ");
    let mut letters = words.trim().chars();
    letters.next().map_or_else(
        || id.to_owned(),
        |first| first.to_uppercase().chain(letters).collect(),
    )
}

/// A name from the folder an old bot made: `sage-export`, as it is asked to call it, is "Sage".
#[must_use]
pub fn name_from_export(folder: &Path) -> Option<String> {
    let id = folder.file_name()?.to_str()?;
    let lower = id.to_ascii_lowercase();
    let cut = ["-export", "_export", " export"]
        .iter()
        .find(|end| lower.ends_with(*end))
        .map_or(id.len(), |end| id.len() - end.len());
    let id = &id[..cut];
    id.chars()
        .any(|c| !matches!(c, '-' | '_' | ' '))
        .then(|| name_from_id(id))
}

fn child_folders(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// The name that `OpenClaw`'s `IDENTITY.md` gives an agent, as in "- **Name:** Molty".
fn identity_name(workspace: &Path) -> Option<String> {
    let text = fs::read_to_string(workspace.join("IDENTITY.md")).ok()?;
    text.lines().find_map(|line| {
        let (key, value) = line
            .trim_start_matches([' ', '\t', '*', '-'])
            .split_once(':')?;
        if !key
            .trim_end_matches(['*', ' ', '\t'])
            .eq_ignore_ascii_case("name")
        {
            return None;
        }
        let name = value.trim_matches(['*', ' ', '\t']);
        let fits = !name.is_empty() && name.len() <= 120 && !name.starts_with('(');
        fits.then(|| name.to_owned())
    })
}

fn open_claw(home: &Path, variable: &dyn Fn(&str) -> Option<String>) -> Vec<ImportCandidate> {
    let chosen = variable("OPENCLAW_STATE_DIR").map(PathBuf::from);
    // Earlier names of the same app; the first that is there is the one in use.
    let named = [".openclaw", ".clawdbot", ".moltbot"].map(|name| home.join(name));
    let Some(root) = chosen.into_iter().chain(named).find(|root| root.is_dir()) else {
        return Vec::new();
    };
    let mut agents = child_folders(&root.join("agents"));
    if agents.is_empty() && root.join("workspace").is_dir() {
        agents.push("main".to_owned());
    }
    let found = agents.into_iter().take(MAX_BOTS_PER_APP).map(|agent| {
        let main = (agent == "main").then(|| root.join("workspace"));
        let places = [
            root.join(format!("workspace-{agent}")),
            root.join("workspace").join(&agent),
        ];
        let workspace = main.into_iter().chain(places).find(|place| place.is_dir());
        let name = workspace.as_deref().and_then(identity_name);
        ImportCandidate {
            app: ImportApp::Openclaw,
            name: name.unwrap_or_else(|| name_from_id(&agent)),
            // An agent without a workspace that is seen is still listed; its bot finds the folder.
            folder: workspace.unwrap_or_else(|| root.join("agents").join(&agent)),
            agent,
        }
    });
    found.collect()
}

fn hermes(home: &Path, variable: &dyn Fn(&str) -> Option<String>) -> Vec<ImportCandidate> {
    let explicit = variable("HERMES_HOME").map(|at| at.trim().to_owned());
    // One that names a profile points two levels below the folder of Hermes.
    let root = explicit.filter(|at| !at.is_empty()).map_or_else(
        || home.join(".hermes"),
        |at| {
            let at = PathBuf::from(at);
            let profiles = at.parent().filter(|p| p.ends_with("profiles"));
            let above = profiles.and_then(Path::parent).map(Path::to_path_buf);
            above.unwrap_or(at)
        },
    );
    if !root.is_dir() {
        return Vec::new();
    }
    let profile =
        |folder: &Path| folder.join("SOUL.md").exists() || folder.join("config.yaml").exists();
    let candidate = |agent: String, name: String, folder: PathBuf| ImportCandidate {
        app: ImportApp::Hermes,
        agent,
        name,
        folder,
    };
    let own =
        profile(&root).then(|| candidate("default".to_owned(), "Hermes".to_owned(), root.clone()));
    let others = child_folders(&root.join("profiles"))
        .into_iter()
        .filter_map(|id| {
            let folder = root.join("profiles").join(&id);
            profile(&folder).then(|| candidate(id.clone(), name_from_id(&id), folder))
        });
    own.into_iter()
        .chain(others)
        .take(MAX_BOTS_PER_APP)
        .collect()
}

/// Whether `id` starts like the random ids of older agents of `OpenBot`.
fn random_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() >= 3
        && parts[..2]
            .iter()
            .zip([8, 4])
            .all(|(part, long)| part.len() == long && part.chars().all(|c| c.is_ascii_hexdigit()))
}

fn open_bot(home: &Path, variable: &dyn Fn(&str) -> Option<String>) -> Vec<ImportCandidate> {
    let config = variable("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let agents = home.join("OpenBot").join("Agents");
    if !config.join("OpenBot").is_dir() && !agents.is_dir() {
        return Vec::new();
    }
    let found = child_folders(&agents).into_iter().take(MAX_BOTS_PER_APP);
    found
        .map(|agent| {
            let id = agent
                .strip_prefix("agent-")
                .or_else(|| agent.strip_prefix("bot-"))
                .unwrap_or(&agent);
            let name = if random_id(id) {
                "OpenBot agent".to_owned()
            } else {
                name_from_id(id)
            };
            ImportCandidate {
                app: ImportApp::Openbot,
                name,
                folder: agents.join(&agent),
                agent,
            }
        })
        .collect()
}

/// The bots that other apps keep under `home`. Only the names of folders and the name line of an `OpenClaw`
/// workspace are read; configurations, keys and databases are never opened.
#[must_use]
pub fn import_sources(
    home: &Path,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Vec<ImportCandidate> {
    let mut found = open_claw(home, variable);
    found.extend(hermes(home, variable));
    found.extend(open_bot(home, variable));
    found
}

/// Folders that hold keys, logins or chat history in those apps.
const NEVER_READ_FOLDERS: [&str; 10] = [
    "credentials",
    "devices",
    "identity",
    "sessions",
    "vault",
    "mcp-tokens",
    "logs",
    "sandboxes",
    "codex-home",
    "node_modules",
];

fn never_read_name(name: &str) -> bool {
    let ends = [
        ".pem",
        ".key",
        ".p12",
        ".keychain",
        ".keychain-db",
        ".sqlite",
        ".db",
        ".db-wal",
        ".db-shm",
    ];
    let holds = ["secret", "token", "credential", "password"];
    let exact = [
        "auth.json",
        "openclaw.json",
        "clawdbot.json",
        "moltbot.json",
        "config.yaml",
        "config.yml",
    ];
    name.starts_with(".env")
        || name.starts_with("auth-profiles")
        || exact.contains(&name)
        || ends.iter().any(|end| name.ends_with(end))
        || holds.iter().any(|word| name.contains(word))
}

/// Why a path may not be read, or `None` when it may.
#[must_use]
pub fn import_read_refusal(path: &Path) -> Option<&'static str> {
    let parts: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    if parts
        .iter()
        .any(|part| part == ".git" || NEVER_READ_FOLDERS.contains(&part.as_str()))
    {
        return Some("it is in a folder that holds keys, logins or chat history");
    }
    let name = parts.last().map_or("", String::as_str);
    never_read_name(name)
        .then_some("it may hold keys or logins; read only the filtered commands for it")
}

/// Why a path may not be read, checking where a link leads as well as its own name.
fn refused(path: &Path) -> Option<&'static str> {
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    import_read_refusal(path).or_else(|| import_read_refusal(&real))
}

/// A line without the query and the sign-in part of the addresses in it.
fn plain_addresses(line: &str) -> String {
    let mut said = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        said.push_str(before);
        let end = after
            .find(|c: char| c.is_whitespace() || "\"'<>)".contains(c))
            .unwrap_or(after.len());
        let (address, tail) = after.split_at(end);
        let host = address.find(['/', '?', '#']).unwrap_or(address.len());
        let address = address[..host]
            .rfind('@')
            .map_or(address, |sign| &address[sign + 1..]);
        said.push_str(address.split('?').next().unwrap_or_default());
        rest = tail;
    }
    said + rest
}

/// `text` with each line that looks like it holds a secret replaced, and how many were. A key block is left out
/// whole.
#[must_use]
pub fn redact_import_text(text: &str) -> (String, usize) {
    let secret: Vec<usize> = scan_bot_text(text)
        .into_iter()
        .filter(|(flag, _)| *flag == BotTextFlag::Secret)
        .map(|(_, at)| at)
        .collect();
    let mut lines = Vec::new();
    let (mut left_out, mut in_key) = (0, false);
    for (at, line) in text.split('\n').enumerate() {
        if in_key {
            in_key = !line.contains("-----END ");
            continue;
        }
        if secret.contains(&(at + 1)) {
            in_key = line.contains("-----BEGIN ") && !line.contains("-----END ");
            left_out += 1;
            lines.push(LEFT_OUT.to_owned());
        } else {
            lines.push(plain_addresses(line));
        }
    }
    (lines.join("\n"), left_out)
}

/// A folder's files, one for each line, each marked when it may not be read.
fn list_folder(path: &Path) -> Result<String, String> {
    let entries = fs::read_dir(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut lines: Vec<String> = entries
        .flatten()
        .map(|entry| {
            let mut shown = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                shown.push('/');
            }
            refused(&entry.path()).map_or_else(
                || shown.clone(),
                |why| format!("{shown}  (never read: {why})"),
            )
        })
        .collect();
    lines.sort();
    Ok(lines.join("\n"))
}

/// What an importing bot is told of a text: without the lines that look like secrets, which it is told of.
#[must_use]
pub fn filtered_for_import(text: &str) -> String {
    let (safe, left_out) = redact_import_text(text);
    if left_out == 0 {
        return safe;
    }
    let lines = if left_out == 1 { "line" } else { "lines" };
    format!("{safe}\n({left_out} {lines} left out; each is marked {LEFT_OUT})")
}

/// What an importing bot reads at `path`: a folder's listing, or a file's text, never a key file.
///
/// # Errors
///
/// When it may not be read, is not there, is too large or is not text.
pub fn read_for_import(path: &Path) -> Result<String, String> {
    if let Some(why) = refused(path) {
        return Err(format!("Not read: {why}."));
    }
    let missing = || format!("{} does not exist.", path.display());
    let found = fs::metadata(path).map_err(|_| missing())?;
    if found.is_dir() {
        return list_folder(path);
    }
    if !found.is_file() || found.len() > READ_MAX_BYTES {
        return Err(crate::words::said(
            "{} is too large to read.",
            &[&path.display().to_string()],
        ));
    }
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(filtered_for_import(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(at: PathBuf, text: &str) {
        fs::create_dir_all(at.parent().expect("parent")).expect("directory");
        fs::write(at, text).expect("written");
    }

    fn root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("orcxide-import-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn the_bots_of_other_apps_are_found_by_their_folders() {
        let home = root("sources");
        write(home.join(".openclaw/agents/main/x"), "");
        write(home.join(".openclaw/agents/research-desk/x"), "");
        write(
            home.join(".openclaw/workspace/IDENTITY.md"),
            "- **Name:** Molty\n",
        );
        write(
            home.join(".openclaw/workspace-research-desk/IDENTITY.md"),
            "- **Name:**\n- **Vibe:** calm\n",
        );
        write(home.join(".hermes/SOUL.md"), "me");
        write(home.join(".hermes/profiles/night-shift/config.yaml"), "");
        write(home.join("OpenBot/Agents/agent-scout/AGENTS.md"), "");
        write(
            home.join("OpenBot/Agents/0a1b2c3d-1111-2222-3333-444455556666/x"),
            "",
        );
        let found = import_sources(&home, &|_| None);
        let names: Vec<(ImportApp, &str)> =
            found.iter().map(|b| (b.app, b.name.as_str())).collect();
        assert_eq!(
            names,
            [
                (ImportApp::Openclaw, "Molty"),
                (ImportApp::Openclaw, "Research desk"),
                (ImportApp::Hermes, "Hermes"),
                (ImportApp::Hermes, "Night shift"),
                (ImportApp::Openbot, "OpenBot agent"),
                (ImportApp::Openbot, "Scout"),
            ]
        );
        assert_eq!(found[0].folder, home.join(".openclaw/workspace"));
        let profile = home.join(".hermes/profiles/night-shift");
        let elsewhere = profile.display().to_string();
        let found = import_sources(&home.join("none"), &|name| {
            (name == "HERMES_HOME").then(|| elsewhere.clone())
        });
        assert_eq!(found.len(), 2);
        assert_eq!(
            name_from_export(Path::new("/d/sage-export")).as_deref(),
            Some("Sage")
        );
        assert_eq!(name_from_export(Path::new("/d/-export")), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn keys_are_never_read_and_secret_lines_are_left_out() {
        let home = root("read");
        for name in [
            ".env",
            "auth.json",
            "api-token.txt",
            "credentials/a.md",
            "state.db",
        ] {
            write(home.join(name), "plain");
            assert!(read_for_import(&home.join(name)).is_err(), "{name}");
        }
        std::os::unix::fs::symlink(home.join(".env"), home.join("notes.md")).expect("linked");
        assert!(read_for_import(&home.join("notes.md")).is_err());
        write(
            home.join("SOUL.md"),
            "I help.\ntoken ghp_abcdefgh12345678\nsee https://user:pw@x.example/a?key=1 now\n-----BEGIN KEY-----\nAAAA\n-----END KEY-----\nbye",
        );
        let read = read_for_import(&home.join("SOUL.md")).expect("read");
        assert!(
            !read.contains("ghp_") && !read.contains("AAAA") && !read.contains("pw@"),
            "{read}"
        );
        assert!(
            read.contains("I help.\n") && read.contains("\nbye\n"),
            "{read}"
        );
        assert!(read.contains("lines left out"), "{read}");
        let listed = read_for_import(&home).expect("listed");
        assert!(listed.contains(".env  (never read"), "{listed}");
        assert!(listed.lines().any(|line| line == "SOUL.md"), "{listed}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_new_bot_is_given_the_guide_the_record_and_the_reply() {
        let home = root("furnish");
        let mut from = ImportedFrom {
            app: ImportApp::Export,
            path: home.join("sage-export"),
            agent: None,
            files: Vec::new(),
            name: "Sage".to_owned(),
            reply: false,
        };
        from.furnish(&home, " I run at nine.\npassword=hunter2hunter2\n")
            .expect("furnished");
        let reply = fs::read_to_string(home.join(REPLY_FILE)).expect("reply");
        assert!(
            reply.starts_with("I run at nine.\n") && !reply.contains("hunter2"),
            "{reply}"
        );
        assert!(from.kickoff().contains(REPLY_FILE));
        assert_eq!(ImportedFrom::of_home(&home), Some(from));
        assert!(
            fs::read_to_string(home.join(GUIDE_FILE))
                .expect("guide")
                .contains("bot import read")
        );
        let _ = fs::remove_dir_all(&home);
    }
}
