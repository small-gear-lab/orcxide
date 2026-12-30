// The setup scripts that the configurations of other tools give away, and the guess from a lock file, are ported from
// Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/workspace-setup/setup-script-imports.ts
//   src/shared/workspace-setup/setup-script-import-{capy,codex-environment,conductor,copilot-setup-steps,
//     cursor-environment,devcontainer,parsers,command-limits,limits}.ts
//   src/shared/workspace-setup/setup-script-package-manager-suggestion.ts
//   src/shared/workspace-setup/posix-setup-step.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A setup script to offer a project that has none. Only values are read out of the files; nothing of them runs.

use std::fs;
use std::path::Path;

use fancy_regex::Regex;
use serde_json::{Map, Value};

const FILE_LIMIT: u64 = 256 * 1024;
const FIELD_LIMIT: usize = 64 * 1024;
const PARTS: usize = 256;
const KEYWORDS: usize = 64;
const SKIPPED: usize = 128;
const TOML_LINES: usize = 4096;

/// What one configuration says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupCandidate {
    /// A guess of the command that installs the dependencies, which the user may change before saving.
    pub guessed: bool,
    pub files: Vec<String>,
    pub setup: String,
    pub archive: Option<String>,
    /// What the configuration says that has no place here.
    pub skipped: Vec<String>,
}

impl SetupCandidate {
    fn new(file: &str, setup: String) -> Self {
        Self {
            files: vec![file.to_owned()],
            setup,
            ..Self::default()
        }
    }
}

type Table = Map<String, Value>;

fn read(root: &Path, file: &str) -> Option<String> {
    let path = root.join(file);
    let found = fs::metadata(&path).ok()?;
    let small = found.is_file() && found.len() <= FILE_LIMIT;
    small.then(|| fs::read_to_string(&path).ok()).flatten()
}

fn object(value: Option<Value>) -> Option<Table> {
    match value? {
        Value::Object(table) => Some(table),
        _ => None,
    }
}

fn json(root: &Path, file: &str) -> Option<Table> {
    let text = read(root, file)?;
    object(serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
}

/// JSON with comments and trailing commas.
fn jsonc(root: &Path, file: &str) -> Option<Table> {
    let text = read(root, file)?;
    let plain = without_comments(text.trim_start_matches('\u{feff}'))?;
    object(serde_json::from_str(&plain).ok())
}

#[must_use]
pub fn without_comments(text: &str) -> Option<String> {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_text = false;
    // Where a comma was written that nothing has followed yet.
    let mut comma = None;
    while let Some(c) = chars.next() {
        if in_text {
            plain.push(c);
            match c {
                '\\' => plain.extend(chars.next()),
                '"' => in_text = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                loop {
                    let next = chars.next()?;
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
                plain.push(' ');
            }
            _ => {
                if matches!(c, '}' | ']')
                    && let Some(at) = comma
                {
                    plain.replace_range(at..=at, " ");
                }
                if !c.is_whitespace() {
                    comma = (c == ',').then_some(plain.len());
                }
                in_text = c == '"';
                plain.push(c);
            }
        }
    }
    Some(plain)
}

fn toml_table(text: &str) -> Option<Table> {
    object(toml::from_str(text).ok())
}

fn table(value: Option<&Value>) -> Option<&Table> {
    value.and_then(Value::as_object)
}

/// Whether a field says something, so that empty placeholders are not reported as skipped.
fn present(source: &Table, fields: &[&str], prefix: &str) -> Vec<String> {
    let says = |value: &Value| match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(list) => !list.is_empty(),
        Value::Object(table) => !table.is_empty(),
        _ => true,
    };
    fields
        .iter()
        .filter(|field| source.get(**field).is_some_and(says))
        .map(|field| format!("{prefix}{field}"))
        .collect()
}

fn line(text: &str) -> String {
    let trimmed = text.trim();
    let fits = text.len() <= FIELD_LIMIT;
    if fits {
        trimmed.to_owned()
    } else {
        String::new()
    }
}

fn joined(parts: &[String]) -> String {
    let command = parts.join("\n");
    if command.len() <= FIELD_LIMIT {
        command
    } else {
        String::new()
    }
}

/// A command written as a text or as a list of texts; empty when it is neither.
fn command(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => line(text),
        Some(Value::Array(items)) if items.len() <= PARTS => {
            let lines = items.iter().filter_map(Value::as_str).map(line);
            joined(&lines.filter(|l| !l.is_empty()).collect::<Vec<_>>())
        }
        _ => String::new(),
    }
}

fn filled(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn skip(skipped: &mut Vec<String>, field: String) {
    if skipped.len() < SKIPPED {
        skipped.push(field);
    }
}

/// What the configurations in `root` offer. The order is the precedence: the first one is offered.
#[must_use]
pub fn setup_candidates(root: &Path) -> Vec<SetupCandidate> {
    [
        superset(root),
        conductor(root),
        codex(root),
        cmux(root),
        cursor(root),
        capy(root),
        package_manager(root),
        copilot(root),
        devcontainer(root),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn superset(root: &Path) -> Option<SetupCandidate> {
    const SHARED: &str = ".superset/config.json";
    const LOCAL: &str = ".superset/config.local.json";
    let config = json(root, SHARED)?;
    let local = json(root, LOCAL);
    let unsupported = |source: &Table| {
        let fields = ["run", "cwd"].into_iter();
        fields
            .filter(|f| source.contains_key(*f))
            .collect::<Vec<_>>()
    };
    let mut skipped: Vec<String> = unsupported(&config)
        .iter()
        .map(|f| (*f).to_owned())
        .collect();
    if let Some(local) = &local {
        skipped.extend(
            unsupported(local)
                .iter()
                .map(|f| format!("config.local.{f}")),
        );
    }
    let mut script = |key: &str| {
        let base = command(config.get(key));
        match local.as_ref().and_then(|l| l.get(key)) {
            None => base,
            Some(value @ (Value::String(_) | Value::Array(_))) => command(Some(value)),
            Some(Value::Object(around)) => {
                for field in around
                    .keys()
                    .filter(|f| !matches!(f.as_str(), "before" | "after"))
                {
                    skip(&mut skipped, format!("config.local.{key}.{field}"));
                }
                let parts = [
                    command(around.get("before")),
                    base,
                    command(around.get("after")),
                ];
                joined(
                    &parts
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>(),
                )
            }
            Some(_) => {
                skip(&mut skipped, format!("config.local.{key}"));
                base
            }
        }
    };
    let setup = filled(script("setup"))?;
    let archive = filled(script("teardown"));
    for key in ["setup", "teardown"] {
        if let Some(around) = table(config.get(key)) {
            for field in ["before", "after"] {
                if around.contains_key(field) {
                    skip(&mut skipped, format!("{key}.{field}"));
                }
            }
        }
    }
    let mut candidate = SetupCandidate::new(SHARED, setup);
    candidate.files.extend(local.map(|_| LOCAL.to_owned()));
    candidate.archive = archive;
    candidate.skipped = skipped;
    Some(candidate)
}

fn conductor(root: &Path) -> Option<SetupCandidate> {
    const SHARED: &str = ".conductor/settings.toml";
    const LOCAL: &str = ".conductor/settings.local.toml";
    let settings = read(root, SHARED).and_then(|t| toml_table(&t));
    let local = read(root, LOCAL).and_then(|t| toml_table(&t));
    let scripts = settings.as_ref().and_then(|s| table(s.get("scripts")));
    let local_scripts = local.as_ref().and_then(|s| table(s.get("scripts")));
    // The file of this computer overrides the shared one key by key.
    let pick = |key: &str| {
        let shared = || (command(scripts.and_then(|s| s.get(key))), false);
        let local = local_scripts.and_then(|s| s.get(key));
        local.map_or_else(shared, |value| (command(Some(value)), true))
    };
    let (setup, setup_local) = pick("setup");
    if setup.is_empty() {
        // Conductor ignores conductor.json once settings.toml exists.
        return settings.is_none().then(|| conductor_json(root)).flatten();
    }
    let (archive, archive_local) = pick("archive");
    let mut files = Vec::new();
    if settings.is_some() {
        files.push(SHARED.to_owned());
    }
    if local.is_some() && (setup_local || archive_local || settings.is_none()) {
        files.push(LOCAL.to_owned());
    }
    let mut skipped: Vec<String> = Vec::new();
    for (source, scripts) in [(&settings, scripts), (&local, local_scripts)] {
        let run = ["run", "run_mode", "auto_run_after_setup"];
        let root_fields = ["environment_variables", "file_include_globs"];
        let found = scripts.map(|s| present(s, &run, "scripts."));
        let of_root = source.as_ref().map(|s| present(s, &root_fields, ""));
        for field in found.into_iter().chain(of_root).flatten() {
            if !skipped.contains(&field) {
                skipped.push(field);
            }
        }
    }
    Some(SetupCandidate {
        guessed: false,
        files,
        setup,
        archive: filled(archive),
        skipped,
    })
}

fn conductor_json(root: &Path) -> Option<SetupCandidate> {
    const FILE: &str = "conductor.json";
    let config = json(root, FILE)?;
    let scripts = table(config.get("scripts"))?;
    let mut candidate = SetupCandidate::new(FILE, filled(command(scripts.get("setup")))?);
    candidate.skipped = present(&config, &["enterpriseDataPrivacy", "runScriptMode"], "");
    for field in ["run", "teardown"] {
        if !command(scripts.get(field)).is_empty() {
            candidate.skipped.push(format!("scripts.{field}"));
        }
    }
    candidate.archive = filled(command(scripts.get("archive")));
    Some(candidate)
}

/// Codex's names for the two paths, unless the script assigns the name itself.
fn renamed(script: &str, theirs: &str, ours: &str) -> String {
    let assigned = Regex::new(&format!(r"(?<!\$)\b{theirs}\s*:?="))
        .is_ok_and(|r| r.is_match(script).unwrap_or(false));
    match Regex::new(&format!(r"\b{theirs}\b")) {
        Ok(name) if !assigned => name.replace_all(script, ours).into_owned(),
        _ => script.to_owned(),
    }
}

fn codex(root: &Path) -> Option<SetupCandidate> {
    const FILE: &str = ".codex/environments/environment.toml";
    let content = read(root, FILE)?;
    if content.split('\n').count() > TOML_LINES {
        return None;
    }
    let config = toml_table(&content.replace("\r\n", "\n"))?;
    let setup = table(config.get("setup"));
    let cleanup = table(config.get("cleanup"));
    let script = |table: Option<&Table>| {
        let script = table?.get("script")?.as_str()?;
        if script.len() > FIELD_LIMIT {
            return None;
        }
        let script = renamed(script.trim(), "CODEX_SOURCE_TREE_PATH", "ORCA_ROOT_PATH");
        filled(renamed(
            &script,
            "CODEX_WORKTREE_PATH",
            "ORCA_WORKTREE_PATH",
        ))
    };
    let mut candidate = SetupCandidate::new(FILE, script(setup)?);
    candidate.archive = script(cleanup);
    let actions = config
        .get("actions")
        .or_else(|| setup.and_then(|s| s.get("actions")))
        .or_else(|| cleanup.and_then(|s| s.get("actions")));
    if let Some(actions) = actions {
        let named = actions
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, value)| {
                let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
                !name.is_empty() && name.chars().all(plain) && value.is_object()
            });
        candidate.skipped = named
            .take(SKIPPED)
            .map(|(name, _)| format!("[actions.{name}]"))
            .collect();
        if candidate.skipped.is_empty() {
            let word = if actions.is_object() {
                "[actions]"
            } else {
                "actions"
            };
            candidate.skipped.push(word.to_owned());
        }
    }
    Some(candidate)
}

fn cmux(root: &Path) -> Option<SetupCandidate> {
    [".cmux/cmux.json", "cmux.json"]
        .into_iter()
        .find_map(|file| cmux_of(file, &json(root, file)?))
}

fn cmux_of(file: &str, config: &Table) -> Option<SetupCandidate> {
    let commands = config.get("commands")?.as_array()?;
    if commands.len() > PARTS {
        return None;
    }
    let plain = |value: Option<&Value>| {
        let text = value.and_then(Value::as_str).unwrap_or_default();
        let text = if text.len() > FIELD_LIMIT { "" } else { text };
        let words: Vec<&str> = text.split_whitespace().collect();
        words.join(" ").to_lowercase()
    };
    let (at, entry, setup) = commands.iter().enumerate().find_map(|(at, value)| {
        let entry = value.as_object()?;
        let written = entry.get("command")?.as_str()?;
        let setup = filled(line(written))?;
        let labels = [plain(entry.get("name")), plain(entry.get("title"))];
        let named = [
            "setup",
            "project setup",
            "workspace setup",
            "repository setup",
        ];
        if labels.iter().any(|label| named.contains(&label.as_str())) {
            return Some((at, entry, setup));
        }
        let keywords = entry.get("keywords").and_then(Value::as_array);
        let keyword = keywords
            .filter(|k| k.len() <= KEYWORDS)
            .is_some_and(|words| {
                let setup = ["setup", "init", "initialize", "install"];
                words
                    .iter()
                    .any(|w| setup.contains(&plain(Some(w)).as_str()))
            });
        let says_setup = || {
            let command = plain(entry.get("command"));
            let mut words = command.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
            labels.iter().any(|label| label.contains("setup")) || words.any(|w| w == "setup")
        };
        (keyword && says_setup()).then_some((at, entry, setup))
    })?;
    let mut candidate = SetupCandidate::new(file, setup);
    let known = ["name", "title", "description", "keywords", "command"];
    let others = entry.keys().filter(|key| !known.contains(&key.as_str()));
    candidate.skipped = others
        .take(SKIPPED)
        .map(|key| format!("commands.{at}.{key}"))
        .collect();
    Some(candidate)
}

fn cursor(root: &Path) -> Option<SetupCandidate> {
    const FILE: &str = ".cursor/environment.json";
    let config = jsonc(root, FILE)?;
    let mut candidate = SetupCandidate::new(FILE, filled(command(config.get("install")))?);
    let cloud = ["start", "terminals", "build", "image", "snapshot"];
    candidate.skipped = present(&config, &cloud, "");
    Some(candidate)
}

fn capy(root: &Path) -> Option<SetupCandidate> {
    const FILE: &str = ".capy/setup.json";
    let config = json(root, FILE)?;
    let scripts = table(config.get("scripts"))?;
    let mut candidate = SetupCandidate::new(FILE, filled(command(scripts.get("initialize")))?);
    candidate.skipped = present(scripts, &["refresh"], "scripts.");
    candidate
        .skipped
        .extend(present(&config, &["startup", "commands"], ""));
    Some(candidate)
}

fn package_manager(root: &Path) -> Option<SetupCandidate> {
    const PACKAGE: &str = "package.json";
    const LOCKS: [(&str, &str); 6] = [
        ("pnpm-lock.yaml", "pnpm"),
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
        ("npm-shrinkwrap.json", "npm"),
    ];
    let package = json(root, PACKAGE)?;
    let named = package.get("packageManager").and_then(Value::as_str);
    let named = named.and_then(|named| {
        let named = named.trim().to_lowercase();
        ["pnpm", "bun", "yarn", "npm"]
            .into_iter()
            .find(|manager| named.starts_with(&format!("{manager}@")))
    });
    let (file, manager) = if let Some(manager) = named {
        (PACKAGE, manager)
    } else {
        let locked: Vec<(&str, &str)> = LOCKS
            .into_iter()
            .filter(|(file, _)| root.join(file).is_file())
            .collect();
        match locked.first() {
            // Lock files of two managers say nothing.
            Some(first) if locked.iter().all(|(_, m)| *m == first.1) => *first,
            Some(_) => return None,
            None => (PACKAGE, "npm"),
        }
    };
    let mut candidate = SetupCandidate::new(file, format!("{manager} install"));
    candidate.guessed = true;
    Some(candidate)
}

fn matches(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).is_ok_and(|r| r.is_match(text).unwrap_or(false))
}

fn copilot(root: &Path) -> Option<SetupCandidate> {
    const FILE: &str = ".github/workflows/copilot-setup-steps.yml";
    let workflow = object(serde_saphyr::from_str(&read(root, FILE)?).ok())?;
    let job = table(table(workflow.get("jobs"))?.get("copilot-setup-steps"))?;
    let steps = job.get("steps")?.as_array()?;
    let mut skipped = present(job, &["services", "env", "container"], "");
    for field in present(&workflow, &["env"], "") {
        if !skipped.contains(&field) {
            skipped.push(field);
        }
    }
    if steps.len() > PARTS {
        return None;
    }
    let run_defaults = |source: &'_ Table| {
        table(source.get("defaults"))
            .and_then(|d| table(d.get("run")))
            .cloned()
            .unwrap_or_default()
    };
    let mut defaults = run_defaults(&workflow);
    defaults.extend(run_defaults(job).into_iter().filter(|(_, v)| !v.is_null()));
    let imported: Vec<Step> = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| {
            step_of(step.as_object()?, &defaults, at).unwrap_or_else(|field| {
                skip(&mut skipped, field);
                None
            })
        })
        .collect();
    let alone = imported.len() == 1;
    let mut commands: Vec<String> = imported.iter().map(|step| step.posix(!alone)).collect();
    if imported.iter().any(|step| step.pipefail) {
        commands.insert(0, "#!/usr/bin/env bash".to_owned());
    }
    let mut candidate = SetupCandidate::new(FILE, filled(joined(&commands))?);
    candidate.skipped = skipped;
    Some(candidate)
}

struct Step {
    run: String,
    directory: Option<String>,
    pipefail: bool,
}

impl Step {
    fn posix(&self, isolate: bool) -> String {
        if !isolate && self.directory.is_none() && !self.pipefail {
            return self.run.clone();
        }
        let mut lines = vec!["(".to_owned()];
        if let Some(directory) = &self.directory {
            lines.push(format!("cd {directory} || exit 1"));
        }
        if self.pipefail {
            lines.push("set -o pipefail".to_owned());
        }
        lines.push(self.run.clone());
        lines.push(")".to_owned());
        lines.join("\n")
    }
}

/// The step of a workflow as a script runs it, or the field that keeps it out.
fn step_of(step: &Table, defaults: &Table, at: usize) -> Result<Option<Step>, String> {
    let refused = |field: &str| format!("steps.{at}.{field}");
    if let Some(uses) = step.get("uses").and_then(Value::as_str) {
        // The workspace is a checkout already; other actions have no shell form.
        return if matches(r"^actions/checkout(@|$)", uses.trim()) {
            Ok(None)
        } else {
            Err(refused("uses"))
        };
    }
    let run = command(step.get("run"));
    if run.is_empty() {
        return Ok(None);
    }
    let shell = step.get("shell").or_else(|| defaults.get("shell"));
    let shell = shell.filter(|shell| !shell.is_null());
    let shell = match shell {
        None => None,
        Some(shell) => match shell.as_str().map(str::trim) {
            Some(shell @ ("bash" | "sh")) => Some(shell),
            _ => return Err(refused("shell")),
        },
    };
    // Actions evaluates these; running the step without them would change it.
    if let Some(field) = ["if", "env"].into_iter().find(|f| step.contains_key(*f)) {
        return Err(refused(field));
    }
    let run = Regex::new(r"\$\{GITHUB_WORKSPACE\}|\$GITHUB_WORKSPACE\b").map_or_else(
        |_| run.clone(),
        |r| r.replace_all(&run, "$${ORCA_WORKTREE_PATH}").into_owned(),
    );
    // What only the runner has: its variables, and `sudo`, which administers a throwaway machine.
    if run.contains("${{")
        || matches(
            r"(^|[^A-Za-z0-9_])sudo\b|\$\{?(GITHUB|RUNNER)_[A-Z_]+",
            &run,
        )
    {
        return Err(refused("run"));
    }
    let directory = step
        .get("working-directory")
        .or_else(|| defaults.get("working-directory"))
        .filter(|value| !value.is_null());
    let directory = match directory {
        None => None,
        Some(directory) => match directory.as_str() {
            Some(d) if matches(r"^[A-Za-z0-9_@%+=:,./][A-Za-z0-9_@%+=:,./-]*$", d) => {
                Some(d.to_owned())
            }
            _ => return Err(refused("working-directory")),
        },
    };
    Ok(Some(Step {
        run,
        directory,
        pipefail: shell == Some("bash"),
    }))
}

fn devcontainer(root: &Path) -> Option<SetupCandidate> {
    let (file, config) = [".devcontainer/devcontainer.json", ".devcontainer.json"]
        .into_iter()
        .find_map(|file| Some((file, jsonc(root, file)?)))?;
    let later = [
        "initializeCommand",
        "postStartCommand",
        "postAttachCommand",
        "features",
    ];
    let mut skipped = present(&config, &later, "");
    let mut commands = Vec::new();
    // What runs once when the container is made, in the order the specification runs them.
    for field in [
        "onCreateCommand",
        "updateContentCommand",
        "postCreateCommand",
    ] {
        match config.get(field) {
            None => {}
            // Named commands run in parallel there; here one after another.
            Some(Value::Object(named)) if named.len() <= PARTS => {
                for (key, value) in named {
                    match filled(single(value)) {
                        Some(command) => commands.push(command),
                        None => skip(&mut skipped, format!("{field}.{key}")),
                    }
                }
            }
            Some(value) => match filled(single(value)) {
                Some(command) => commands.push(command),
                None => skip(&mut skipped, field.to_owned()),
            },
        }
    }
    let mut candidate = SetupCandidate::new(file, filled(joined(&commands))?);
    candidate.skipped = skipped;
    Some(candidate)
}

/// One lifecycle command of a dev container for a shell; empty when it cannot be said there.
fn single(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let mut command = text.clone();
            for (pattern, ours) in [
                (
                    r"\$\{(?:container|local)WorkspaceFolderBasename\}",
                    "$${ORCA_WORKSPACE_NAME}",
                ),
                (
                    r"\$\{(?:container|local)WorkspaceFolder\}",
                    "$${ORCA_WORKTREE_PATH}",
                ),
                (
                    r"\$\{(?:local|container)Env:([A-Za-z_][A-Za-z0-9_]*)\}",
                    "$${$1}",
                ),
            ] {
                if let Ok(pattern) = Regex::new(pattern) {
                    command = pattern.replace_all(&command, ours).into_owned();
                }
            }
            // A variable of the specification that is left is a "bad substitution" for bash.
            let left = r"\$\{(?:(?:local|container)Env:|devcontainerId\}|(?:container|local)WorkspaceFolder)";
            if matches(left, &command) {
                String::new()
            } else {
                line(&command)
            }
        }
        // The arguments of a program: joined only when none needs quoting.
        Value::Array(items) => {
            let args: Option<Vec<&str>> = items
                .iter()
                .map(|item| {
                    let arg = item.as_str()?;
                    matches(r"^[A-Za-z0-9_@%+=:,./-]+$", arg).then_some(arg)
                })
                .collect();
            args.map_or_else(String::new, |args| line(&args.join(" ")))
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests;
