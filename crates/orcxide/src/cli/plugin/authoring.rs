//! `orcxide plugin create` and `release-entry`: writing a plugin and offering it in a catalog.
//!
//! The commands and their words follow Orca (<https://github.com/stablyai/orca>) at commit 219953a35e:
//! `src/cli/specs/plugin.ts`, `src/cli/plugins/authoring/plugin-create.ts`,
//! `src/cli/plugins/authoring/plugin-content-templates.ts` (the icons and the colors of the themes) and
//! `src/cli/plugins/authoring/plugin-release-entry.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::json;

use super::super::orca::{Call, Failure, Reply};
use super::{INVALID, set_exit_code};
use crate::icon_theme;
use crate::marketplace::release::{Release, content_hash};
use crate::plugins::{Manifest, read_manifest};

/// What `plugin create` can write.
pub const TEMPLATES: &[&str] = &["theme", "icon-theme", "command", "panel", "mcp-server"];

const FILE_ICON: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><path fill=\"#82cfff\" d=\"M3 1h7l3 3v11H3z\"/></svg>\n";
const FOLDER_ICON: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><path fill=\"#ffd479\" d=\"M1 3h5l2 2h7v9H1z\"/></svg>\n";
const MARKDOWN_ICON: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><path fill=\"#b48cff\" d=\"M3 1h7l3 3v11H3z\"/></svg>\n";

/// A text of a manifest, quoted.
fn quoted(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// The files of a template, each with its path in the plugin.
fn template(template: &str, name: &str) -> Option<Vec<(&'static str, String)>> {
    let named = quoted(name);
    let manifest = |description: &str, rest: &str| {
        format!(
            "description = {}\nversion = \"0.1.0\"\n\n{rest}",
            quoted(description)
        )
    };
    let files = match template {
        "theme" => vec![(
            "plugin.toml",
            manifest(
                "A dark app theme.",
                &format!(
                    "[[themes]]\nname = {named}\nmode = \"dark\"\n\n[themes.colors]\n\
                     background = \"#1b1430\"\nforeground = \"#e8e0ff\"\n\
                     \"primary.background\" = \"#b48cff\"\n\"primary.foreground\" = \"#1b1430\"\n"
                ),
            ),
        )],
        "icon-theme" => vec![
            (
                "plugin.toml",
                manifest(
                    "File and folder icons.",
                    &format!("[[icon_themes]]\ntitle = {named}\npath = \"icons/theme.json\"\n"),
                ),
            ),
            (
                "icons/theme.json",
                format!(
                    "{:#}\n",
                    json!({
                        "schemaVersion": 1,
                        "icons": {"file": "icons/file.svg", "folder": "icons/folder.svg",
                            "folder-open": "icons/folder.svg"},
                        "fileNames": {"readme.md": "icons/markdown.svg"},
                        "fileExtensions": {"md": "icons/markdown.svg"},
                    })
                ),
            ),
            ("icons/file.svg", FILE_ICON.to_owned()),
            ("icons/folder.svg", FOLDER_ICON.to_owned()),
            ("icons/markdown.svg", MARKDOWN_ICON.to_owned()),
        ],
        "command" => vec![(
            "plugin.toml",
            manifest(
                "A command that runs in a terminal of the workspace.",
                &format!("[[commands]]\ntitle = {named}\nrun = \"git status\"\n"),
            ),
        )],
        "panel" => vec![(
            "plugin.toml",
            manifest(
                "A panel that shows what its command prints, as Markdown.",
                &format!(
                    "[[panels]]\ntitle = {named}\nrun = \"printf '## Recent commits\\\\n\\\\n'; git log --format='- %s' -10\"\n"
                ),
            ),
        )],
        "mcp-server" => vec![(
            "plugin.toml",
            manifest(
                "An MCP server that is offered to the agents.",
                "[[mcp_servers]]\nname = \"example\"\nurl = \"https://example.com/mcp\"\n",
            ),
        )],
        _ => return None,
    };
    Some(files)
}

/// The id of a folder name: lowercase words joined by `-`.
fn id_of(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    words.join("-")
}

/// `dir` of the call, or the directory it was given in.
fn folder(call: &Call) -> PathBuf {
    call.optional("dir")
        .map_or_else(|| call.here.to_path_buf(), |dir| call.here.join(dir))
}

pub fn create(call: &Call) -> Result<Reply, Failure> {
    let dir = call.here.join(call.required("dir")?);
    let kind = call.required("template")?;
    let id = id_of(&dir);
    let name = call.optional("name").unwrap_or(&id);
    let files = template(kind, name).ok_or_else(|| {
        Failure::argument(format!("--template is one of {}.", TEMPLATES.join(", ")))
    })?;
    // Only into a new or empty folder; a `.git` may be there, as authors often start with one.
    if let Ok(entries) = fs::read_dir(&dir) {
        if entries.flatten().any(|entry| entry.file_name() != ".git") {
            return Err(Failure::argument(format!(
                "{} is not empty; choose a new or empty folder",
                dir.display()
            )));
        }
    } else if dir.exists() {
        return Err(Failure::argument(format!(
            "{} exists and is not a folder",
            dir.display()
        )));
    }
    let mut written = Vec::new();
    for (file, content) in files {
        let target = dir.join(file);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(Failure::runtime)?;
        }
        fs::File::create_new(&target)
            .and_then(|mut out| out.write_all(content.as_bytes()))
            .map_err(Failure::runtime)?;
        written.push(file);
    }
    let mut text = format!("Created a {kind} plugin in {}", dir.display());
    for file in &written {
        let _ = write!(text, "\n  {file}");
    }
    let _ = write!(
        text,
        "\nCheck it with `orcxide plugin validate {}`.",
        dir.display()
    );
    Ok(Reply {
        result: json!({"path": dir, "template": kind, "files": written}),
        text,
    })
}

/// The manifest of the plugin in `dir` and its text, as orcxide reads it, with every file it names looked at.
pub(super) fn checked(dir: &Path) -> Result<(Manifest, String), String> {
    let text = fs::read_to_string(dir.join("plugin.toml"))
        .map_err(|error| format!("plugin.toml: {error}"))?;
    let manifest = read_manifest(&text).map_err(|error| format!("plugin.toml: {error}"))?;
    let within = |path: &str| {
        let home = dir.canonicalize().map_err(|error| error.to_string())?;
        let file = home
            .join(path)
            .canonicalize()
            .map_err(|error| format!("{path}: {error}"))?;
        if file.starts_with(&home) && file.is_file() {
            Ok(file)
        } else {
            Err(format!("{path}: not a file of the plugin"))
        }
    };
    for action in manifest.commands.iter().chain(&manifest.panels) {
        if action.title.trim().is_empty() || action.run.trim().is_empty() {
            return Err("a command or panel needs a title and what it runs".to_owned());
        }
    }
    for theme in &manifest.icon_themes {
        icon_theme::read(dir, &theme.path)?;
    }
    for new in &manifest.new_files {
        if let Some(template) = &new.template {
            within(template)?;
        }
    }
    for image in manifest.cover.iter().chain(&manifest.screenshots) {
        within(&image.path)?;
    }
    Ok((manifest, text))
}

fn invalid(why: String) -> Failure {
    set_exit_code(INVALID);
    Failure::new("plugin_invalid", why)
}

/// The directory that the committed files are copied to, removed when it is let go.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What git prints when it is run in `dir`.
fn git(dir: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(arguments)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

/// Numbers the directories that releases are hashed in.
static COPIES: AtomicU32 = AtomicU32::new(0);

/// The release of the committed head of the plugin in `dir`, and where it is in its repository.
fn release(dir: &Path) -> Result<(Release, String), String> {
    let git = |arguments: &[&str]| git(dir, arguments);
    let commit = git(&["rev-parse", "HEAD"])?.trim().to_owned();
    let path = git(&["rev-parse", "--show-prefix"])?
        .trim()
        .trim_end_matches('/')
        .to_owned();
    // What is hashed is what is committed.
    if !git(&["status", "--porcelain", "--", "."])?
        .trim()
        .is_empty()
    {
        return Err("commit what was changed in the plugin folder first".to_owned());
    }
    let version = checked(dir)?.0.version;
    if version.is_empty() {
        return Err("plugin.toml names no version".to_owned());
    }
    let number = COPIES.fetch_add(1, Ordering::Relaxed);
    let copy = Scratch(
        std::env::temp_dir().join(format!("orcxide-release-{}-{number}", std::process::id())),
    );
    let listed = git(&["ls-files", "-z", "--", "."])?;
    for file in listed.split('\0').filter(|file| !file.is_empty()) {
        let (from, to) = (dir.join(file), copy.0.join(file));
        let linked = from.symlink_metadata().map_err(|error| error.to_string())?;
        if !linked.is_file() {
            return Err(format!("{file}: a plugin holds plain files only"));
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::copy(from, to).map_err(|error| error.to_string())?;
    }
    let release = Release {
        version,
        commit,
        content_hash: content_hash(&copy.0)?,
        minimum: None,
        images: None,
    };
    Ok((release, path))
}

pub fn release_entry(call: &Call) -> Result<Reply, Failure> {
    let dir = folder(call);
    let (release, path) = release(&dir).map_err(invalid)?;
    let entry = serde_json::to_value(&release).map_err(Failure::runtime)?;
    let mut text = String::new();
    if !path.is_empty() {
        let _ = write!(
            text,
            "Catalog source path (set \"path\" in this plugin's \"source\"): {}\n\n",
            json!(path)
        );
    }
    let _ = write!(
        text,
        "Catalog release entry for HEAD (newest first in \"releases\"):\n{entry:#}"
    );
    Ok(Reply {
        result: json!({"path": dir, "sourcePath": path, "entry": entry}),
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_each_template_writes_is_a_valid_plugin() {
        let root = std::env::temp_dir().join(format!("orcxide-authoring-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for kind in TEMPLATES {
            let dir = root.join(kind);
            for (file, content) in template(kind, "My \"Plugin\"").expect("known") {
                let target = dir.join(file);
                fs::create_dir_all(target.parent().expect("parent")).expect("directory");
                fs::write(target, content).expect("written");
            }
            checked(&dir).unwrap_or_else(|why| panic!("{kind}: {why}"));
        }
        let dir = root.join("icon-theme");
        fs::remove_file(dir.join("icons/file.svg")).expect("removed");
        assert!(checked(&dir).is_err());
        assert_eq!(id_of(Path::new("/x/My Cool_plugin!")), "my-cool-plugin");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_release_is_of_what_is_committed() {
        let root = std::env::temp_dir().join(format!("orcxide-release-of-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("plugins/run");
        fs::create_dir_all(&dir).expect("directory");
        for (file, content) in template("command", "Run").expect("known") {
            fs::write(dir.join(file), content).expect("written");
        }
        let git = |arguments: &[&str]| git(&root, arguments).expect("git");
        git(&["init", "--quiet"]);
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "c",
        ]);
        let expected = content_hash(&dir).expect("hashed");
        let (release_of, path) = release(&dir).expect("released");
        assert_eq!(path, "plugins/run");
        assert_eq!(release_of.content_hash, expected);
        assert_eq!(release_of.version, "0.1.0");
        assert!(release_of.well_formed());
        fs::write(dir.join("extra"), "x").expect("written");
        assert!(release(&dir).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
