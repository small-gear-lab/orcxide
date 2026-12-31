// Adding agents from the official ACP registry is ported from Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/main/acp/registry/acp-registry-catalog.ts
//   src/main/acp/registry/acp-registry-archive.ts
//   src/main/acp/registry/acp-registry-managed-package.ts
//   src/main/acp/registry/custom-acp-registry-install.ts
//   src/shared/acp/acp-registry-types.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The official ACP registry: which agents publish builds, and how one is put on this machine, in a folder of its
//! own under the data of orcxide.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;
use serde_json::Value;

use crate::i18n::{tr, trf};

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

/// The entries that are agents of the catalog already, by their ids in the registry.
const BUILT_IN: [(&str, &str); 17] = [
    ("antigravity-acp", "antigravity"),
    ("auggie", "aug"),
    ("cline", "cline"),
    ("codebuddy-code", "codebuddy"),
    ("cursor", "cursor"),
    ("devin", "devin"),
    ("factory-droid", "droid"),
    ("github-copilot-cli", "copilot"),
    ("goose", "goose"),
    ("grok-build", "grok"),
    ("kilo", "kilo"),
    ("kimi", "kimi"),
    ("kimi-code", "kimi"),
    ("kiro", "kiro"),
    ("opencode", "opencode"),
    ("opencode-v2", "opencode2"),
    ("qwen-code", "qwen-code"),
];

/// How an entry is put on the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distribution {
    Binary,
    Npx,
    Uvx,
}

impl Distribution {
    /// As the settings file keeps it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::Npx => "npx",
            Self::Uvx => "uvx",
        }
    }
}

/// A build for one system.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Binary {
    pub archive: String,
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub sha256: Option<String>,
}

/// A package of npm or of `PyPI`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Package {
    /// Its name with the version.
    #[serde(rename = "package")]
    pub spec: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct Offered {
    #[serde(default)]
    binary: BTreeMap<String, Binary>,
    npx: Option<Package>,
    uvx: Option<Package>,
}

#[derive(Debug, Deserialize)]
struct Listing {
    id: String,
    name: Option<String>,
    version: String,
    #[serde(default)]
    description: String,
    distribution: Offered,
}

/// An agent of the registry, as this machine can have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// The agent of the catalog that it is.
    pub built_in: Option<&'static str>,
    pub binary: Option<Binary>,
    pub npx: Option<Package>,
    pub uvx: Option<Package>,
}

impl Entry {
    /// What it can be installed from: a build with a checksum first, then the packages, then a build without.
    pub fn distributions(&self) -> Vec<Distribution> {
        let binary = self.binary.as_ref();
        [
            (
                Distribution::Binary,
                binary.is_some_and(|b| b.sha256.is_some()),
            ),
            (Distribution::Npx, self.npx.is_some()),
            (Distribution::Uvx, self.uvx.is_some()),
            (
                Distribution::Binary,
                binary.is_some_and(|b| b.sha256.is_none()),
            ),
        ]
        .into_iter()
        .filter_map(|(kind, offered)| offered.then_some(kind))
        .collect()
    }

    /// What starts it, as it is shown before it is added.
    pub fn preview(&self, distribution: Distribution) -> String {
        let words: Vec<&str> = match (distribution, &self.binary, &self.npx, &self.uvx) {
            (Distribution::Binary, Some(binary), ..) => {
                let cmd = binary.cmd.strip_prefix("./").unwrap_or(&binary.cmd);
                std::iter::once(cmd)
                    .chain(binary.args.iter().map(String::as_str))
                    .collect()
            }
            (Distribution::Npx, _, Some(npx), _) => ["npx", "-y", &npx.spec]
                .into_iter()
                .chain(npx.args.iter().map(String::as_str))
                .collect(),
            (Distribution::Uvx, _, _, Some(uvx)) => ["uvx", &uvx.spec]
                .into_iter()
                .chain(uvx.args.iter().map(String::as_str))
                .collect(),
            _ => Vec::new(),
        };
        words.join(" ")
    }

    /// The variables that its distribution asks for.
    pub fn environment(&self, distribution: Distribution) -> Option<&BTreeMap<String, String>> {
        match distribution {
            Distribution::Binary => self.binary.as_ref().map(|b| &b.env),
            Distribution::Npx => self.npx.as_ref().map(|p| &p.env),
            Distribution::Uvx => self.uvx.as_ref().map(|p| &p.env),
        }
    }
}

/// The name the registry has for builds of this machine.
pub fn target() -> String {
    format!("linux-{}", std::env::consts::ARCH)
}

fn secure(url: &str) -> bool {
    let rest = url.strip_prefix("https://");
    rest.is_some_and(|rest| {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !host.contains('@') && !url.contains(char::is_whitespace)
    })
}

fn is_version(version: &str) -> bool {
    version.len() <= 64
        && version.starts_with(|c: char| c.is_ascii_digit())
        && !version.contains("..")
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c))
}

/// Whether `id` can name a folder.
fn is_folder(id: &str) -> bool {
    id.len() <= 128
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn is_checksum(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// The entries of the registry that can be had for `target`, by name. One that is not as it should be is left out
/// alone.
pub fn catalog(json: &str, target: &str) -> Result<Vec<Entry>, String> {
    let value: Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let agents = value.get("agents").and_then(Value::as_array);
    let agents =
        agents.ok_or_else(|| tr("Could not load the Official ACP Registry.").to_owned())?;
    let mut entries: Vec<Entry> = agents
        .iter()
        .filter_map(|agent| Listing::deserialize(agent).ok())
        .filter(|listing| is_folder(&listing.id) && is_version(&listing.version))
        .filter_map(|mut listing| {
            let binary = listing.distribution.binary.remove(target).filter(|binary| {
                secure(&binary.archive) && binary.sha256.as_deref().is_none_or(is_checksum)
            });
            let built_in = BUILT_IN.iter().find(|(id, _)| *id == listing.id);
            let built_in = built_in.map(|(_, agent)| *agent);
            let Offered { npx, uvx, .. } = listing.distribution;
            if binary.is_none() && npx.is_none() && uvx.is_none() && built_in.is_none() {
                return None;
            }
            let name = listing.name.map(|name| name.trim().to_owned());
            Some(Entry {
                name: name
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| listing.id.clone()),
                id: listing.id,
                version: listing.version,
                description: listing.description.trim().to_owned(),
                built_in,
                binary,
                npx,
                uvx,
            })
        })
        .collect();
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    Ok(entries)
}

/// The programs that fetch and unpack.
#[derive(Debug, Clone)]
pub struct Tools {
    pub curl: PathBuf,
    pub tar: PathBuf,
    pub unzip: PathBuf,
    pub npm: PathBuf,
    pub uv: PathBuf,
}

impl Default for Tools {
    fn default() -> Self {
        // A test reaches no network: it names stand-ins of its own.
        let found = |name: &str| {
            PathBuf::from(if cfg!(test) {
                format!("/nonexistent/{name}")
            } else {
                name.to_owned()
            })
        };
        Self {
            curl: found("curl"),
            tar: "tar".into(),
            unzip: "unzip".into(),
            npm: found("npm"),
            uv: found("uv"),
        }
    }
}

/// Get `url`, into `to` or else as text.
fn get(tools: &Tools, url: &str, to: Option<&Path>) -> Result<String, String> {
    if !secure(url) {
        return Err(trf("{} is not an https address", &[url]));
    }
    let mut command = Command::new(&tools.curl);
    command.args([
        "-q",
        "--silent",
        "--show-error",
        "--fail",
        "--location",
        "--globoff",
    ]);
    command.args(["--proto", "=https", "--proto-redir", "=https"]);
    command.args(["--connect-timeout", "30", "--max-time", "600"]);
    if let Some(to) = to {
        command.arg("--output").arg(to);
    }
    command.args(["--config", "-"]);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{}: {error}", tools.curl.display()))?;
    if let Some(mut input) = child.stdin.take() {
        let config = format!("url = \"{}\"\n", crate::http::quoted(url));
        input
            .write_all(config.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    let done = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !done.status.success() {
        return Err(said(&done.stderr, &done.stdout));
    }
    String::from_utf8(done.stdout).map_err(|error| error.to_string())
}

/// The end of what a program that failed said.
fn said(errors: &[u8], output: &[u8]) -> String {
    let text = String::from_utf8_lossy(if errors.is_empty() { output } else { errors });
    let text = text.trim();
    let from = text.char_indices().rev().nth(599).map_or(0, |(at, _)| at);
    text[from..].to_owned()
}

fn run(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let done = command
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if done.status.success() {
        Ok(())
    } else {
        Err(format!("{program}: {}", said(&done.stderr, &done.stdout)))
    }
}

/// The entries of the registry, as it is now.
pub fn fetch(tools: &Tools) -> Result<Vec<Entry>, String> {
    catalog(&get(tools, REGISTRY_URL, None)?, &target())
}

/// Where what was installed of the entry `id` is, under the data of orcxide.
pub fn folder(data: &Path, id: &str) -> Option<PathBuf> {
    is_folder(id).then(|| data.join("acp-agents").join(id))
}

/// The data of orcxide of this user.
pub fn data_of_user() -> Option<PathBuf> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("XDG_DATA_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("orcxide"))
}

/// Take out what was installed of the entry `id`.
pub fn remove(data: &Path, id: &str) -> Result<(), String> {
    let folder = folder(data, id).ok_or_else(|| tr("Invalid ACP registry agent id").to_owned())?;
    match fs::remove_dir_all(&folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// `cmd` of a build as a path inside it: nothing that could leave it.
fn member(cmd: &str) -> Option<PathBuf> {
    let path = Path::new(cmd.strip_prefix("./").unwrap_or(cmd));
    let inside = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (inside && !path.as_os_str().is_empty()).then(|| path.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Archive {
    Tar,
    Zip,
    File,
}

fn archive(url: &str) -> Option<Archive> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_lowercase();
    let ends = |suffixes: &[&str]| suffixes.iter().any(|end| path.ends_with(end));
    if ends(&[".tar.gz", ".tgz"]) {
        Some(Archive::Tar)
    } else if ends(&[".zip"]) {
        Some(Archive::Zip)
    } else if ends(&[".tar.bz2", ".tbz2", ".tar.xz", ".txz", ".7z", ".rar"]) {
        None
    } else {
        Some(Archive::File)
    }
}

/// Download the build into `root/<version>`, checked against its checksum, and give its program.
fn install_binary(
    tools: &Tools,
    root: &Path,
    entry: &Entry,
    binary: &Binary,
) -> Result<PathBuf, String> {
    let member = member(&binary.cmd).ok_or_else(|| {
        trf(
            "Unsupported binary path “{}” in the registry",
            &[&binary.cmd],
        )
    })?;
    let format = archive(&binary.archive).ok_or_else(|| {
        trf(
            "{} uses an archive format orcxide cannot unpack automatically. Install it directly and add it as a custom agent.",
            &[&entry.name],
        )
    })?;
    let beside = || {
        let listed = get(tools, &format!("{}.sha256", binary.archive), None).ok()?;
        let first = listed.split_whitespace().next()?;
        is_checksum(first).then(|| first.to_owned())
    };
    let checksum = binary.sha256.clone().or_else(beside);
    let checksum = checksum.ok_or_else(|| {
        trf(
            "{} {} publishes no SHA-256 checksum, so orcxide will not install it automatically.",
            &[&entry.name, &entry.version],
        )
    })?;
    let version = root.join(&entry.version);
    let staging = root.join(format!(".{}.partial", entry.version));
    let failed = |error: std::io::Error| error.to_string();
    let unpack = || -> Result<(), String> {
        let _ = fs::remove_dir_all(&staging);
        let content = staging.join("content");
        fs::create_dir_all(&content).map_err(failed)?;
        let download = staging.join("download");
        get(tools, &binary.archive, Some(&download))?;
        let found = crate::marketplace::release::sha256(&fs::read(&download).map_err(failed)?);
        if !found.eq_ignore_ascii_case(&checksum) {
            return Err(trf(
                "The download of {} does not have its published SHA-256 checksum.",
                &[&entry.name],
            ));
        }
        match format {
            Archive::Tar => run(Command::new(&tools.tar)
                .arg("-xzf")
                .arg(&download)
                .arg("--no-same-owner")
                .arg("-C")
                .arg(&content))?,
            Archive::Zip => run(Command::new(&tools.unzip)
                .args(["-q", "-o"])
                .arg(&download)
                .arg("-d")
                .arg(&content))?,
            Archive::File => {
                let to = content.join(&member);
                fs::create_dir_all(to.parent().unwrap_or(&content)).map_err(failed)?;
                fs::copy(&download, to).map_err(failed)?;
            }
        }
        // A link of the archive is not to lead out of it.
        let program = fs::canonicalize(content.join(&member)).map_err(failed)?;
        let inside = fs::canonicalize(&content).map_err(failed)?;
        if !program.starts_with(&inside) || !program.is_file() {
            return Err(trf(
                "Unsupported binary path “{}” in the registry",
                &[&binary.cmd],
            ));
        }
        executable(&program).map_err(failed)?;
        let _ = fs::remove_dir_all(&version);
        fs::rename(&content, &version).map_err(failed)
    };
    let done = unpack();
    let _ = fs::remove_dir_all(&staging);
    done.map(|()| version.join(member))
}

#[cfg(unix)]
fn executable(program: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(program, fs::Permissions::from_mode(0o755))
}

/// The name and version of a package that is pinned to one.
fn pinned(spec: &str, distribution: Distribution) -> Option<(&str, &str)> {
    let spec = spec.trim();
    if spec.len() > 256 || spec.starts_with('-') || spec.contains(char::is_whitespace) {
        return None;
    }
    let (name, version) = match spec.split_once("==") {
        Some(pair) if distribution == Distribution::Uvx => pair,
        _ => spec.rsplit_once('@')?,
    };
    let version = version.strip_prefix('v').unwrap_or(version);
    let exact = version.split(['-', '+']).next().unwrap_or_default();
    let numbers: Vec<&str> = exact.split('.').collect();
    let exact = numbers.len() == 3
        && numbers
            .iter()
            .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    (!name.is_empty() && exact && !name.contains("..")).then_some((name, version))
}

fn is_program_name(name: &str) -> bool {
    !name.is_empty() && is_folder(name)
}

/// The command that npm installed for the package `name`, of those its manifest names.
fn npm_program(root: &Path, id: &str, name: &str, version: &str) -> Option<PathBuf> {
    let manifest = root
        .join("lib/node_modules")
        .join(name)
        .join("package.json");
    let manifest: Value = serde_json::from_str(&fs::read_to_string(manifest).ok()?).ok()?;
    let said = |key| manifest.get(key).and_then(Value::as_str);
    if said("name") != Some(name) || said("version") != Some(version) {
        return None;
    }
    let base = name.rsplit('/').next()?;
    let program = match manifest.get("bin")? {
        Value::String(_) => base,
        Value::Object(all) => {
            let mut names = all.keys().filter(|n| is_program_name(n));
            let preferred = [base, id].into_iter().find(|n| all.contains_key(*n));
            preferred.or_else(|| names.next().map(String::as_str))?
        }
        _ => return None,
    };
    let program = root.join("bin").join(program);
    (is_program_name(base) && program.exists()).then_some(program)
}

/// Install the package into `root/<version>`, apart from what else npm and uv have, and give its program.
fn install_package(
    tools: &Tools,
    root: &Path,
    entry: &Entry,
    distribution: Distribution,
    package: &Package,
) -> Result<PathBuf, String> {
    let (name, version) = pinned(&package.spec, distribution).ok_or_else(|| {
        trf(
            "Registry package \"{}\" must specify an exact pinned version.",
            &[&package.spec],
        )
    })?;
    let kind = if distribution == Distribution::Npx {
        "npm"
    } else {
        "python"
    };
    let install = root.join(&entry.version).join(kind);
    let bin = install.join("bin");
    fs::create_dir_all(&bin).map_err(|error| error.to_string())?;
    let program = if distribution == Distribution::Npx {
        run(Command::new(&tools.npm)
            .args(["install", "--global", "--no-audit", "--no-fund"])
            .arg(&package.spec)
            .arg("--prefix")
            .arg(&install)
            .env_remove("NPM_CONFIG_PREFIX")
            .env("npm_config_prefix", &install))?;
        npm_program(&install, &entry.id, name, version)
    } else {
        run(Command::new(&tools.uv)
            .args(["tool", "install", "--force"])
            .arg(&package.spec)
            .env("UV_TOOL_DIR", &install)
            .env("UV_TOOL_BIN_DIR", &bin))?;
        let base = name.rsplit('/').next().unwrap_or(name);
        let without = base.strip_suffix("-acp").unwrap_or(base);
        [entry.id.as_str(), base, without]
            .into_iter()
            .filter(|n| is_program_name(n))
            .map(|n| bin.join(n))
            .find(|program| program.exists())
    };
    program.ok_or_else(|| {
        trf(
            "Installed {}, but could not locate its executable binary.",
            &[&package.spec],
        )
    })
}

/// Put `entry` on the machine, and give the command that starts it.
pub fn install(
    tools: &Tools,
    data: &Path,
    entry: &Entry,
    distribution: Distribution,
) -> Result<Vec<String>, String> {
    if entry.built_in.is_some() {
        return Err(trf("{} is already built in to orcxide.", &[&entry.name]));
    }
    let root =
        folder(data, &entry.id).ok_or_else(|| tr("Invalid ACP registry agent id").to_owned())?;
    let missing = || trf("Could not add {}.", &[&entry.name]);
    let (program, args) = match distribution {
        Distribution::Binary => {
            let binary = entry.binary.as_ref().ok_or_else(missing)?;
            (install_binary(tools, &root, entry, binary)?, &binary.args)
        }
        Distribution::Npx | Distribution::Uvx => {
            let package = if distribution == Distribution::Npx {
                entry.npx.as_ref()
            } else {
                entry.uvx.as_ref()
            };
            let package = package.ok_or_else(missing)?;
            let program = install_package(tools, &root, entry, distribution, package)?;
            (program, &package.args)
        }
    };
    let program = program.to_string_lossy().into_owned();
    Ok(std::iter::once(program)
        .chain(args.iter().cloned())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand_in;

    const SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn listed(id: &str, distribution: &str) -> String {
        format!(r#"{{"id":"{id}","name":"{id}","version":"1.2.3","distribution":{distribution}}}"#)
    }

    #[test]
    fn the_catalog_keeps_what_can_be_had_here_and_drops_one_bad_entry_alone() {
        let build = |url: &str| {
            format!(
                r#"{{"binary":{{"linux-x86_64":{{"archive":"{url}","cmd":"./a","sha256":"{SHA}"}}}}}}"#
            )
        };
        let agents = [
            listed("plain", &build("https://example.com/a.tar.gz")),
            listed("unsafe", &build("http://example.com/a.tar.gz")),
            listed("goose", &build("https://example.com/a.tar.gz")),
            listed("../up", r#"{"npx":{"package":"x@1.0.0"}}"#),
            listed("other-system", r#"{"binary":{}}"#),
            r#"{"id":"broken"}"#.to_owned(),
            listed(
                "packaged",
                r#"{"npx":{"package":"@a/b@1.0.0","args":["acp"]}}"#,
            ),
        ];
        let json = format!(r#"{{"agents":[{}]}}"#, agents.join(","));
        let found = catalog(&json, "linux-x86_64").expect("catalog");
        let ids: Vec<&str> = found.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["goose", "packaged", "plain"]);
        assert_eq!(found[0].built_in, Some("goose"));
        assert_eq!(found[1].preview(Distribution::Npx), "npx -y @a/b@1.0.0 acp");
        assert_eq!(found[2].distributions(), [Distribution::Binary]);
    }

    #[test]
    fn a_package_must_be_pinned_and_a_path_must_stay_inside() {
        assert_eq!(
            pinned("@a/b@1.0.0", Distribution::Npx),
            Some(("@a/b", "1.0.0"))
        );
        assert_eq!(
            pinned("b==1.0.0-rc.1", Distribution::Uvx),
            Some(("b", "1.0.0-rc.1"))
        );
        for spec in ["b", "b@latest", "b@^1.0.0", "-b@1.0.0", "@a/b"] {
            assert_eq!(pinned(spec, Distribution::Npx), None, "{spec}");
        }
        assert_eq!(member("./bin/a"), Some("bin/a".into()));
        for cmd in ["../a", "/a", "a/../../b", ""] {
            assert_eq!(member(cmd), None, "{cmd}");
        }
    }

    /// A `curl` that writes the file `served` where it is told to.
    fn served(root: &Path, served: &Path) -> Tools {
        let curl = root.join("curl");
        stand_in::write(
            &curl,
            &format!(
                "#!/bin/sh\ncat >/dev/null\nwhile [ $# -gt 0 ]; do [ \"$1\" = --output ] && cp {} \"$2\"; shift; done\n",
                served.display()
            ),
        );
        Tools {
            curl,
            ..Tools::default()
        }
    }

    #[test]
    fn a_build_is_installed_only_with_its_checksum_and_removed_from_its_folder_alone() {
        let root = std::env::temp_dir().join(format!("orcxide-registry-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("source")).expect("directory");
        fs::write(root.join("source/agent"), "#!/bin/sh\n").expect("write");
        let packed = root.join("agent.tar.gz");
        run(Command::new("tar")
            .arg("-czf")
            .arg(&packed)
            .arg("-C")
            .arg(root.join("source"))
            .arg("agent"))
        .expect("packed");
        let checksum = crate::marketplace::release::sha256(&fs::read(&packed).expect("read"));
        let tools = served(&root, &packed);
        let mut entry = Entry {
            id: "mine".to_owned(),
            name: "Mine".to_owned(),
            version: "1.0.0".to_owned(),
            description: String::new(),
            built_in: None,
            binary: Some(Binary {
                archive: "https://example.com/agent.tar.gz".to_owned(),
                cmd: "./agent".to_owned(),
                args: vec!["acp".to_owned()],
                env: BTreeMap::new(),
                sha256: Some(SHA.to_owned()),
            }),
            npx: None,
            uvx: None,
        };
        let data = root.join("data");
        let refused = install(&tools, &data, &entry, Distribution::Binary);
        assert!(refused.expect_err("another file").contains("SHA-256"));
        assert!(!data.join("acp-agents/mine/1.0.0").exists());
        if let Some(binary) = &mut entry.binary {
            binary.sha256 = Some(checksum);
        }
        let command = install(&tools, &data, &entry, Distribution::Binary).expect("installed");
        let program = data.join("acp-agents/mine/1.0.0/agent");
        assert_eq!(command, [program.display().to_string(), "acp".to_owned()]);
        assert!(program.is_file());
        assert!(remove(&data, "..").is_err());
        remove(&data, "mine").expect("removed");
        assert!(!data.join("acp-agents/mine").exists());
        assert!(data.join("acp-agents").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_package_is_installed_into_its_own_folder() {
        let root = std::env::temp_dir().join(format!("orcxide-npm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let npm = root.join("npm");
        // The last argument is the folder to install into.
        stand_in::write(
            &npm,
            "#!/bin/sh\nfor last; do :; done\nmkdir -p $last/lib/node_modules/thing $last/bin\n\
             echo '{\"name\":\"thing\",\"version\":\"2.0.0\",\"bin\":{\"thing-acp\":\"a.js\"}}' \
             >$last/lib/node_modules/thing/package.json\n: >$last/bin/thing-acp\n",
        );
        let tools = Tools {
            npm,
            ..Tools::default()
        };
        let package = Package {
            spec: "thing@2.0.0".to_owned(),
            ..Package::default()
        };
        let entry = Entry {
            id: "thing".to_owned(),
            name: "Thing".to_owned(),
            version: "2.0.0".to_owned(),
            description: String::new(),
            built_in: None,
            binary: None,
            npx: Some(package),
            uvx: None,
        };
        let command = install(&tools, &root, &entry, Distribution::Npx).expect("installed");
        let program = root.join("acp-agents/thing/2.0.0/npm/bin/thing-acp");
        assert_eq!(command, [program.display().to_string()]);
        let _ = fs::remove_dir_all(&root);
    }
}
