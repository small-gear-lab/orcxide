// Finding newer releases of the agents' command line tools and running their updates is ported from Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/agent-launch/installation/agent-cli-update.ts
//   src/shared/updater/agent-cli-update-mode.ts
//   src/main/agent-cli-update/agent-cli-update-agents.ts
//   src/main/agent-cli-update/agent-cli-update-plan.ts
//   src/main/agent-cli-update/agent-cli-latest-release.ts
//   src/main/agent-cli-update/agent-cli-installed-version.ts
//   src/main/agent-cli-update/agent-cli-own-install.ts
//   src/main/agent-cli-update/agent-cli-homebrew-install.ts
//   src/main/agent-cli-update/agent-cli-updater-process.ts
//   src/main/agent-cli-update/agent-cli-updater-output.ts
//   src/main/agent-cli-update/agent-cli-version-read-note.ts
//   src/main/agent-cli-update/agent-cli-auto-update-admission.ts
//   src/main/agent-cli-update/agent-cli-local-update.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The command line tools of the agents: which have a newer release, and how each is updated. What is asked over the
//! network goes through [`Host::fetch`], which tests stand in for.

mod age_gate;

use std::cmp::Ordering;
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};
use crate::updates::order;

/// The agents whose tools are looked at, in the order of Orca's list.
pub const PRODUCTS: &[&str] = &[
    "claude",
    "codex",
    "grok",
    "opencode",
    "opencode2",
    "omp",
    "copilot",
    "kimi",
    "cursor",
    "hermes",
    "goose",
    "aug",
    "kilo",
    "mimo-code",
    "qwen-code",
    "devin",
    "codebuddy",
    "antigravity",
    "dsh",
];

pub fn product(agent: &str) -> &'static str {
    let known = orcxide_core::AGENTS.iter().find(|a| a.id == agent);
    known.map_or("", orcxide_core::Agent::cli_product)
}

/// How many updates run at once.
pub const AT_ONCE: usize = 3;
/// An updater is stopped after this long; going quiet is how a download looks.
const UPDATER_MOST: Duration = Duration::from_mins(30);
const VERSION_MOST: Duration = Duration::from_secs(30);
/// What is kept of the output of an updater, from its end.
const OUTPUT_BYTES: usize = 64 * 1024;
/// `OpenCode` 1.x, Kilo and `MiMo` ask this of an install they do not recognise, and then wait.
const UNANSWERABLE: &str = "Install anyways?";

/// What the setting "Agent CLI updates" says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Remind,
    Auto,
}

/// The mode in effect for what was chosen, `""` for nothing. A new user has a quiet first day with reminders only,
/// after which updates are installed by themselves (`default_on`).
pub fn mode(chosen: &str, default_on: bool) -> Mode {
    match chosen {
        "off" => Mode::Off,
        "remind" => Mode::Remind,
        "auto" => Mode::Auto,
        _ if default_on => Mode::Auto,
        _ => Mode::Remind,
    }
}

/// The first `x.y.z`, with what follows it after `-`, in what a tool prints for `--version`.
pub fn version_of(output: &str) -> Option<String> {
    let bytes = output.as_bytes();
    let digits = |from: usize| {
        let end = bytes[from..].iter().position(|b| !b.is_ascii_digit());
        end.map_or(bytes.len(), |end| from + end)
    };
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let major = digits(at);
        let minor = (bytes.get(major) == Some(&b'.')).then(|| digits(major + 1));
        let patch = minor
            .filter(|&end| end > major + 1 && bytes.get(end) == Some(&b'.'))
            .map(|end| (end, digits(end + 1)))
            .filter(|&(dot, end)| end > dot + 1);
        let Some((_, mut end)) = patch else {
            at = major;
            continue;
        };
        if bytes.get(end) == Some(&b'-') {
            let rest = bytes[end + 1..]
                .iter()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                .count();
            if rest > 0 {
                end += 1 + rest;
            }
        }
        return Some(output[at..end].to_owned());
    }
    None
}

/// How two versions of a command line stand to each other.
pub fn compare(a: &str, b: &str) -> Ordering {
    order(a).cmp(&order(b))
}

/// Where the newest release of a tool is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The channel of Claude's own downloads.
    Claude,
    /// npm's tag named after Claude's update channel.
    ClaudeNpm,
    Npm(&'static str),
    Github {
        repository: &'static str,
        prefix: &'static str,
    },
    Cask(String),
    Formula(String),
    /// The registry of the Agent Client Protocol, by the id there.
    Registry(&'static str),
    /// The manifest of Antigravity for this computer.
    Antigravity,
    /// What `grok update --check --json` names.
    Grok,
}

/// What Update does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// The tool's own command, with these arguments.
    Run(&'static [&'static str]),
    /// A command or an address for the user.
    Manual(String),
}

/// The keg of Homebrew that holds `real`: its name, and whether it is a cask.
fn keg(real: &Path) -> Option<(String, bool)> {
    let mut parts = real.iter().map(|part| part.to_string_lossy());
    while let Some(part) = parts.next() {
        if part == "Cellar" || part == "Caskroom" {
            return Some((parts.next()?.into_owned(), part == "Caskroom"));
        }
    }
    None
}

fn brew_upgrade((keg, cask): &(String, bool)) -> String {
    format!("brew upgrade {}{keg}", if *cask { "--cask " } else { "" })
}

/// The keg through which Homebrew, not the maker, delivers the updates of this install.
fn delivering(agent: &str, installed: &str, real: &Path) -> Option<(String, bool)> {
    let (kegs, cask): (&[&str], bool) = match agent {
        "claude" => (&["claude-code", "claude-code@latest"], true),
        "codex" => (&["codex"], true),
        "grok" => (&["grok-build"], true),
        "opencode" => (&["opencode"], false),
        "kimi" => (&["kimi-code"], false),
        "mimo-code" => (&["mimo-code"], false),
        "qwen-code" => (&["qwen-code"], false),
        "devin" => (&["devin-cli"], true),
        _ => return None,
    };
    let owner = keg(real)?;
    let early = agent == "opencode" && compare(installed, "2.0.0") == Ordering::Less;
    (owner.1 == cask && kegs.contains(&owner.0.as_str()) && !early).then_some(owner)
}

fn from_npm(real: &Path) -> bool {
    real.iter().any(|part| part == "node_modules")
}

/// The command of the maker that installs the agent, or else `or`.
fn installer(agent: &str, or: &str) -> String {
    let known = orcxide_core::AGENTS.iter().find(|a| a.id == agent);
    let command = known.and_then(orcxide_core::Agent::install_command);
    command.unwrap_or(or).to_owned()
}

pub fn source(agent: &str, installed: &str, real: &Path) -> Option<Source> {
    if let Some((keg, cask)) = delivering(agent, installed, real) {
        return Some(if cask {
            Source::Cask(keg)
        } else {
            Source::Formula(keg)
        });
    }
    let github = |repository, prefix| Source::Github { repository, prefix };
    Some(match agent {
        "claude" if from_npm(real) => Source::ClaudeNpm,
        "claude" => Source::Claude,
        "codex" => github("openai/codex", "rust-v"),
        "grok" => Source::Grok,
        "opencode" if compare(installed, "2.0.0") == Ordering::Less => Source::Npm("opencode-ai"),
        "opencode" | "opencode2" => Source::Npm("@opencode/cli"),
        "omp" => Source::Npm("@oh-my-pi/pi-coding-agent"),
        "copilot" => Source::Npm("@github/copilot"),
        "kimi" => Source::Npm("@moonshot-ai/kimi-code"),
        "cursor" => Source::Registry("cursor"),
        "hermes" => github("NousResearch/hermes-agent", "v"),
        "goose" => github("aaif-goose/goose", "v"),
        "aug" => Source::Npm("@augmentcode/auggie"),
        "kilo" => Source::Npm("@kilocode/cli"),
        "mimo-code" => Source::Npm("@mimo-ai/cli"),
        "qwen-code" => Source::Npm("@qwen-code/qwen-code"),
        "devin" => Source::Registry("devin"),
        "codebuddy" => Source::Npm("@tencent-ai/codebuddy-code"),
        "antigravity" => Source::Antigravity,
        "dsh" => Source::Npm("@deepseek-ai/dsh"),
        _ => return None,
    })
}

pub fn plan(agent: &str, installed: &str, real: &Path) -> Plan {
    // `grok`, `hermes` and `dsh` say their own of Homebrew below.
    if let Some(keg) = delivering(agent, installed, real) {
        return Plan::Manual(brew_upgrade(&keg));
    }
    let before = |version| compare(installed, version) == Ordering::Less;
    match agent {
        "codex" if before("0.126.0") => Plan::Manual(if from_npm(real) {
            "npm install -g @openai/codex@latest".to_owned()
        } else {
            installer("codex", "codex update")
        }),
        "opencode" | "opencode2" | "kilo" | "mimo-code" => Plan::Run(&["upgrade"]),
        "kimi" if before("2.0.0") => {
            Plan::Manual(installer("kimi", "https://moonshotai.github.io/kimi-code/"))
        }
        "kimi" => Plan::Run(&["update", "--yes"]),
        "qwen-code" if before("0.20.0") => Plan::Manual(installer(
            "qwen-code",
            "npm install -g @qwen-code/qwen-code@latest",
        )),
        "hermes" => Plan::Manual(if keg(real).is_some_and(|(keg, _)| keg == "hermes-agent") {
            installer(
                "hermes",
                "https://hermes-agent.nousresearch.com/docs/getting-started/installation",
            )
        } else {
            "hermes update".to_owned()
        }),
        "aug" => Plan::Manual("npm install -g @augmentcode/auggie@latest".to_owned()),
        "devin" => Plan::Manual("devin update".to_owned()),
        "dsh" => Plan::Manual(match keg(real) {
            Some(keg) if keg.0 == "deepseek-harness" => brew_upgrade(&keg),
            _ => "npm install -g @deepseek-ai/dsh@latest".to_owned(),
        }),
        _ => Plan::Run(&["update"]),
    }
}

/// The upgrade of the manager that owns the install, where mise or Volta does.
fn managed(agent: &str, real: &Path) -> Option<String> {
    let parts: Vec<_> = real.iter().map(|part| part.to_string_lossy()).collect();
    let after = |before: [&str; 2]| {
        let at = parts.windows(2).position(|two| two == before)?;
        parts.get(at + 2)
    };
    if let Some(tool) = after(["mise", "installs"]) {
        return Some(format!("mise upgrade {tool}"));
    }
    parts.iter().any(|part| part == ".volta").then(|| {
        let package = match source(agent, "0.0.0", Path::new("")) {
            Some(Source::Npm(package)) => package,
            _ if agent == "claude" => "@anthropic-ai/claude-code",
            _ if agent == "codex" => "@openai/codex",
            _ => agent,
        };
        format!("volta install {package}@latest")
    })
}

/// The computer the tools are on, and the way their releases are asked for.
#[derive(Clone)]
pub struct Host {
    /// Where the commands are looked for.
    pub search: OsString,
    pub home: PathBuf,
    /// The body of the address, or why there is none.
    pub fetch: Fetch,
}

pub type Fetch = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// Ask with `curl`. No redirect is followed, and nothing of the user is sent.
pub fn fetch_with_curl() -> Fetch {
    Arc::new(|url| {
        let request = crate::http::Request {
            method: "GET",
            url: url.to_owned(),
            headers: vec![("User-Agent".to_owned(), "orcxide".to_owned())],
            seconds: Some(10),
            ..Default::default()
        };
        let mut response = crate::http::send(&["curl"], &request).map_err(|e| e.to_string())?;
        if response.status != 200 {
            return Err(format!("{url} answered {}", response.status));
        }
        response.text(8 << 20).map_err(|e| e.to_string())
    })
}

/// The user's own copy of a tool, as it is found.
#[derive(Debug, Clone)]
pub struct Found {
    pub agent: &'static str,
    pub program: PathBuf,
    /// The installed file behind any link, which says how it was installed.
    pub real: PathBuf,
}

/// The first of the commands of `agent` on the search path.
pub fn find(agent: &str, host: &Host) -> Option<Found> {
    let known = orcxide_core::AGENTS.iter().find(|a| a.id == agent)?;
    let program = known.installed(&host.search)?;
    let real = program.canonicalize().ok()?;
    Some(Found {
        agent: known.id,
        program,
        real,
    })
}

struct Ran {
    /// `None` when it was stopped or ended by a signal.
    code: Option<i32>,
    output: String,
    stopped: Option<String>,
}

fn keep(output: &Mutex<Vec<u8>>, mut from: impl Read + Send + 'static) {
    let mut chunk = [0; 4096];
    loop {
        match from.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let Ok(mut output) = output.lock() else { break };
                output.extend_from_slice(&chunk[..read]);
                let over = output.len().saturating_sub(OUTPUT_BYTES);
                output.drain(..over);
            }
        }
    }
}

/// Run `command` without input, for at most `most`, and stop it when it asks what cannot be answered.
fn run(command: &mut Command, host: &Host, most: Duration) -> std::io::Result<Ran> {
    let mut child = command
        .env("PATH", &host.search)
        .env("HOME", &host.home)
        .current_dir(&host.home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so that what the updater starts is stopped with it.
        .process_group(0)
        .spawn()?;
    let output = Arc::new(Mutex::new(Vec::new()));
    let readers: Vec<_> = [
        child.stdout.take().map(|from| {
            let output = output.clone();
            std::thread::spawn(move || keep(&output, from))
        }),
        child.stderr.take().map(|from| {
            let output = output.clone();
            std::thread::spawn(move || keep(&output, from))
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    let started = Instant::now();
    let said = || {
        let output = output.lock().map_or_else(|_| Vec::new(), |o| o.clone());
        String::from_utf8_lossy(&output).into_owned()
    };
    let stop = |child: &std::process::Child| {
        if let Some(group) = i32::try_from(child.id())
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    };
    let mut stopped = None;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if said().contains(UNANSWERABLE) {
            stopped = Some(tr("Stopped because the updater asked a question orcxide can't answer. Update it the way you installed it, or run the command in a terminal.").to_owned());
        } else if started.elapsed() >= most {
            stopped = Some(trf(
                "Stopped after {} minutes without finishing.",
                &[&(most.as_secs() / 60).to_string()],
            ));
        }
        if stopped.is_some() {
            stop(&child);
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // A child that the updater left behind can hold the output open.
    let left = Instant::now();
    while readers.iter().any(|reader| !reader.is_finished()) {
        if left.elapsed() > Duration::from_secs(5) {
            stop(&child);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(Ran {
        code: status.code().filter(|_| stopped.is_none()),
        output: said(),
        stopped,
    })
}

/// What `--version` of the tool says.
pub fn installed_version(found: &Found, host: &Host) -> Option<String> {
    let ran = run(
        Command::new(&found.program).arg("--version"),
        host,
        VERSION_MOST,
    )
    .ok()?;
    let version = version_of(&ran.output)?;
    // Calendar builds of Cursor append the hash of a commit, which reads as a prerelease.
    Some(match found.agent {
        "cursor" => version.split('-').next()?.to_owned(),
        _ => version,
    })
}

fn json(text: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

fn is_release(version: &str) -> bool {
    version_of(version).as_deref() == Some(version)
}

/// Claude's own `autoUpdatesChannel`; managed settings win over the user's, and Claude takes the latest by itself.
fn claude_channel(host: &Host) -> &'static str {
    let files = [
        host.home.join(".claude/settings.json"),
        PathBuf::from("/etc/claude-code/managed-settings.json"),
    ];
    let channel = files
        .iter()
        .filter_map(|file| json(&std::fs::read_to_string(file).ok()?).ok())
        .filter_map(
            |settings| match settings.get("autoUpdatesChannel")?.as_str()? {
                "stable" => Some("stable"),
                "latest" => Some("latest"),
                _ => None,
            },
        )
        .next_back();
    channel.unwrap_or("latest")
}

const REGISTRY: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
const ANTIGRAVITY: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";

/// The newest release that `source` names.
pub fn latest(source: &Source, found: &Found, host: &Host) -> Result<String, String> {
    let ask = |url: &str| (host.fetch)(url);
    let field = |url: &str, pointer: &str| {
        let answer = json(&ask(url)?)?;
        let value = answer.pointer(pointer).and_then(|v| v.as_str());
        value
            .map(str::to_owned)
            .ok_or_else(|| format!("{url}: no version"))
    };
    let npm = |package: &str, tag: &str| {
        let package = package.replace('/', "%2f");
        field(
            &format!("https://registry.npmjs.org/{package}/{tag}"),
            "/version",
        )
    };
    let version = match source {
        Source::Claude => ask(&format!(
            "https://downloads.claude.ai/claude-code-releases/{}",
            claude_channel(host)
        ))?
        .trim()
        .to_owned(),
        Source::ClaudeNpm => npm("@anthropic-ai/claude-code", claude_channel(host))?,
        Source::Npm(package) => npm(package, "latest")?,
        Source::Github { repository, prefix } => {
            let url = format!("https://api.github.com/repos/{repository}/releases/latest");
            let tag = field(&url, "/tag_name")?;
            let version = tag.strip_prefix(prefix);
            version
                .ok_or_else(|| format!("{repository}: unexpected tag {tag}"))?
                .to_owned()
        }
        Source::Cask(cask) => field(
            &format!("https://formulae.brew.sh/api/cask/{cask}.json"),
            "/version",
        )?,
        Source::Formula(formula) => field(
            &format!("https://formulae.brew.sh/api/formula/{formula}.json"),
            "/versions/stable",
        )?,
        Source::Registry(id) => {
            let answer = json(&ask(REGISTRY)?)?;
            let agents = answer.get("agents").and_then(|a| a.as_array());
            let entry = agents.into_iter().flatten().find(|a| a["id"] == *id);
            let version = entry.and_then(|entry| entry["version"].as_str());
            version
                .ok_or_else(|| format!("{id}: not in the registry"))?
                .to_owned()
        }
        Source::Antigravity => {
            let cpu = match std::env::consts::ARCH {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                other => return Err(format!("no Antigravity build for {other}")),
            };
            let musl = if cfg!(target_env = "musl") {
                "_musl"
            } else {
                ""
            };
            field(&format!("{ANTIGRAVITY}/linux_{cpu}{musl}.json"), "/version")?
        }
        Source::Grok => {
            let ran = run(
                Command::new(&found.program).args(["update", "--check", "--json"]),
                host,
                VERSION_MOST,
            )
            .map_err(|error| error.to_string())?;
            let line = ran.output.lines().find(|line| line.starts_with('{'));
            let answer = json(line.unwrap_or(&ran.output))?;
            let version = answer["latestVersion"].as_str();
            version.ok_or("grok named no release")?.to_owned()
        }
    };
    if is_release(&version) {
        Ok(version)
    } else {
        Err(format!("not a version: {version}"))
    }
}

/// A tool of the user's that has a newer release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub agent: &'static str,
    pub installed: String,
    pub latest: String,
    /// What Update runs; for one that orcxide cannot run, the command or the address for the user.
    pub command: String,
    /// Why no command applies.
    pub message: Option<String>,
    pub runnable: bool,
}

impl Update {
    pub fn is_address(&self) -> bool {
        !self.runnable && self.command.starts_with("https://")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// Not installed, or its version or the release could not be read.
    Unknown,
    Current,
    Behind(Update),
}

/// The folder of the installed file, when this account cannot write to it.
fn unwritable(real: &Path) -> Option<&Path> {
    let directory = real.parent()?;
    rustix::fs::access(directory, rustix::fs::Access::WRITE_OK)
        .is_err()
        .then_some(directory)
}

/// What the update of `found` is, from `installed` to `latest`.
pub fn update_of(found: &Found, installed: String, latest: String) -> Update {
    let agent = found.agent;
    let mut update = Update {
        agent,
        installed,
        latest,
        command: String::new(),
        message: None,
        runnable: false,
    };
    if let Some(command) = managed(agent, &found.real) {
        update.command = command;
        return update;
    }
    let plan = plan(agent, &update.installed, &found.real);
    let writes = match &plan {
        Plan::Run(_) => true,
        Plan::Manual(command) => command.starts_with("npm install -g "),
    };
    // Copilot runs the newest copy in a cache of the user's own, whatever its launcher is.
    let elsewhere = agent == "copilot" || (agent == "qwen-code" && !from_npm(&found.real));
    if let Some(directory) = unwritable(&found.real).filter(|_| writes && !elsewhere) {
        let message = trf(
            "orcxide can't update {}: it's installed in {}, which this account can't write to. Update it with the tool that installed it.",
            &[product(agent), &directory.display().to_string()],
        );
        update.command.clone_from(&message);
        update.message = Some(message);
        return update;
    }
    match plan {
        Plan::Run(arguments) => {
            let program = found.program.file_name().unwrap_or_default();
            update.command = format!("{} {}", program.to_string_lossy(), arguments.join(" "));
            update.runnable = true;
        }
        Plan::Manual(command) => update.command = command,
    }
    update
}

/// Whether `agent` is behind.
pub fn check(agent: &str, host: &Host) -> Checked {
    let Some(found) = find(agent, host) else {
        return Checked::Unknown;
    };
    let Some(installed) = installed_version(&found, host) else {
        return Checked::Unknown;
    };
    let Some(source) = source(found.agent, &installed, &found.real) else {
        return Checked::Unknown;
    };
    match latest(&source, &found, host) {
        Ok(latest) if compare(&installed, &latest) == Ordering::Less => {
            Checked::Behind(update_of(&found, installed, latest))
        }
        Ok(_) => Checked::Current,
        Err(error) => {
            eprintln!("orcxide: {agent} not checked: {error}");
            Checked::Unknown
        }
    }
}

/// Why an update did not land.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub output: String,
    /// Set once something was run.
    pub command: Option<String>,
}

/// An output as a person reads it afterwards: plain text, and a line that redraws itself keeps its last frame.
pub fn plain(text: &str) -> String {
    let mut plain = String::new();
    let mut escape = false;
    let mut sequence = String::new();
    for c in text.chars() {
        if escape {
            sequence.push(c);
            if sequence.len() > 1 && ('@'..='~').contains(&c) || sequence.len() == 1 && c != '[' {
                // A far move back to the start of the line is a spinner redrawing.
                let moved = sequence.trim_start_matches('[').trim_end_matches('D');
                if sequence.ends_with('D') && moved.len() >= 3 {
                    plain.push('\r');
                }
                escape = false;
            }
        } else if c == '\u{1b}' {
            escape = true;
            sequence.clear();
        } else {
            plain.push(c);
        }
    }
    let lines: Vec<&str> = plain
        .split('\n')
        .map(|line| {
            let mut frames = line.rsplit('\r');
            frames.find(|frame| !frame.trim().is_empty()).unwrap_or("")
        })
        .collect();
    lines.join("\n").trim().to_owned()
}

/// Run the update of `agent`, and judge it by the version that is read afterwards.
pub fn update(agent: &str, host: &Host) -> Result<(), Failure> {
    let failed = |output: String| Failure {
        output,
        command: None,
    };
    let Some(found) = find(agent, host) else {
        return Err(failed(trf(
            "No {} command of your own was found on this computer.",
            &[agent],
        )));
    };
    // An unread version compares equal to every gate, so the agent's own update still runs.
    let installed = installed_version(&found, host).unwrap_or_default();
    let planned = update_of(&found, installed, String::new());
    if !planned.runnable {
        let said = planned
            .message
            .clone()
            .unwrap_or_else(|| format!("{}\n{}", tr("Run this to update:"), planned.command));
        return Err(failed(said));
    }
    let Plan::Run(arguments) = plan(found.agent, &planned.installed, &found.real) else {
        return Err(failed(tr("Couldn't verify update").to_owned()));
    };
    let ran = run(
        Command::new(&found.program).args(arguments),
        host,
        UPDATER_MOST,
    )
    .map_err(|error| Failure {
        output: error.to_string(),
        command: Some(planned.command.clone()),
    })?;
    // The update may have moved the binary.
    let now = find(agent, host).unwrap_or(found);
    let after = installed_version(&now, host);
    let newest = after.as_deref().and_then(|after| {
        let source = source(now.agent, after, &now.real)?;
        latest(&source, &now, host).ok()
    });
    // The version decides when it can be read: a failed run that left the newest is done, and a clean exit that
    // is still behind is not.
    let current = match (&after, &newest) {
        (Some(after), Some(newest)) => compare(after, newest) != Ordering::Less,
        _ => ran.code == Some(0),
    };
    if current {
        return Ok(());
    }
    let location = if now.real == now.program {
        now.program.display().to_string()
    } else {
        format!("{} ({})", now.program.display(), now.real.display())
    };
    let name = product(now.agent);
    let reads = match (&after, &newest) {
        (None, _) => trf(
            "orcxide could not read the version of {} after the update.",
            &[&location],
        ),
        (Some(after), None) => trf("orcxide reads {} {} from {}.", &[name, after, &location]),
        (Some(after), Some(newest)) => trf(
            "orcxide reads {} {} from {}; the latest release is {}.",
            &[name, after, &location, newest],
        ),
    };
    let gate = age_gate::note(host, name, &planned.command, &ran.output).unwrap_or_default();
    let said = [
        plain(&ran.output),
        ran.stopped.unwrap_or_default(),
        reads,
        gate,
    ];
    let said: Vec<String> = said.into_iter().filter(|s| !s.is_empty()).collect();
    Err(Failure {
        output: said.join("\n\n"),
        command: Some(planned.command),
    })
}

/// Whether the settings file lets Claude be updated by itself.
fn permits(file: &Path, chosen: bool) -> bool {
    match std::fs::read_to_string(file) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        Ok(text) => json(text.trim_start_matches('\u{feff}')).is_ok_and(|settings| {
            settings
                .get("minimumVersion")
                .is_none_or(serde_json::Value::is_null)
                && (chosen || settings.get("autoUpdates") != Some(&false.into()))
                && !disables(&|name| {
                    let value = settings.get("env")?.get(name)?.as_str()?;
                    Some(value.to_owned())
                })
        }),
    }
}

/// Whether the environment turns updates off.
pub fn disables(variable: &dyn Fn(&str) -> Option<String>) -> bool {
    [
        "DISABLE_AUTOUPDATER",
        "DISABLE_UPDATES",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    ]
    .iter()
    .filter_map(|name| variable(name))
    .any(|value| !value.is_empty() && !matches!(value.to_lowercase().as_str(), "0" | "false"))
}

/// An ELF file of the user's own that others cannot write.
fn own_native(file: &Path) -> bool {
    let Ok(data) = file.symlink_metadata() else {
        return false;
    };
    let mut head = [0; 4];
    data.is_file()
        && data.uid() == rustix::process::getuid().as_raw()
        && data.permissions().mode() & 0o100 != 0
        && data.permissions().mode() & 0o6022 == 0
        && std::fs::File::open(file).is_ok_and(|mut f| f.read_exact(&mut head).is_ok())
        && head == *b"\x7fELF"
}

/// Whether the update of `update` may run by itself: only installs whose layout is known. `chosen` is whether the
/// user chose "Auto-update" themself; `variable` reads the environment the agent is started with.
pub fn may_update_by_itself(
    update: &Update,
    host: &Host,
    chosen: bool,
    variable: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let release =
        |v: &str| v.split('.').count() == 3 && v.split('.').all(|n| n.parse::<u64>().is_ok());
    if !update.runnable || !release(&update.installed) || !release(&update.latest) {
        return false;
    }
    let Some(found) = find(update.agent, host) else {
        return false;
    };
    match update.agent {
        // The native install of Claude Code, as its installer lays it out.
        "claude" => {
            let program = host.home.join(".local/bin/claude");
            let version = host
                .home
                .join(".local/share/claude/versions")
                .join(&update.installed);
            let claude = host.home.join(".claude");
            found.program == program
                && std::fs::read_link(&program).is_ok_and(|to| {
                    program
                        .parent()
                        .is_some_and(|dir| dir.join(to) == found.real)
                })
                && found.real == version
                && own_native(&found.real)
                && variable("CLAUDE_CONFIG_DIR").is_none()
                && !disables(variable)
                && !Path::new("/etc/claude-code/managed-settings.json").exists()
                && !Path::new("/etc/claude-code/managed-settings.d").exists()
                && [
                    claude.join("settings.json"),
                    claude.join("settings.local.json"),
                    host.home.join(".claude.json"),
                ]
                .iter()
                .all(|file| permits(file, chosen))
        }
        // The layout of OpenCode 2's installer: a shim beside the binary.
        "opencode2" => {
            let program = host.home.join(".opencode/bin/opencode2");
            found.program == program
                && found.real == program
                && std::fs::read(&program).is_ok_and(|text| {
                    text == b"#!/bin/sh\nexec \"$(dirname \"$0\")/opencode\" \"$@\"\n"
                })
                && own_native(&program.with_file_name("opencode"))
        }
        // Codex is only updated by itself on macOS in Orca.
        _ => false,
    }
}

/// When the quiet first day ends, and what was said on the cards; kept beside the other state.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Seconds since 1970 when auto-update becomes the mode of one who chose none.
    pub auto_from: u64,
    /// The card that says so was answered.
    pub announced: bool,
    /// The card of updates was last closed then, listing these releases.
    pub closed_at: u64,
    pub seen: Vec<String>,
}

const DAY: u64 = 24 * 60 * 60;

impl Kept {
    /// Start the first day, or bring it back within a day of `now` after a clock was set back.
    pub const fn start(&mut self, now: u64) {
        if self.auto_from == 0 || self.auto_from > now + DAY {
            self.auto_from = now + DAY;
        }
    }

    pub const fn default_on(&self, now: u64) -> bool {
        self.auto_from != 0 && now >= self.auto_from
    }

    /// Whether the card may offer `offers` at `now`: at most once a day, and only for a release it did not list.
    pub fn offers(&self, offers: &[String], now: u64) -> bool {
        offers.iter().any(|offer| !self.seen.contains(offer))
            && now >= self.closed_at.min(now) + DAY
    }

    pub fn close(&mut self, offers: Vec<String>, now: u64) {
        self.closed_at = now;
        self.seen = offers;
    }
}

#[cfg(test)]
mod tests;
