//! The recipes of per-workspace environments that an `orca.yaml` names under `environmentRecipes`: reading them,
//! checking one without running it, and running its steps.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35e:
//!   `src/shared/workspace-setup/orca-yaml.ts` (`normalizeVmRecipes`)
//!   `src/shared/remote-runtime/ephemeral-vm-recipes/ephemeral-vm-recipes.ts`
//!   `src/shared/remote-runtime/ephemeral-vm-recipes/ephemeral-vm-recipe-doctor.ts`
//!   `src/shared/remote-runtime/ephemeral-vm-recipes/ephemeral-vm-recipe-env.ts`
//!   `src/shared/remote-runtime/ephemeral-vm-recipes/ephemeral-vm-recipe-process.ts`
//!   `src/shared/remote-runtime/ephemeral-vm-recipes/ephemeral-vm-recipe-runner.ts`
//!   `src/shared/remote-runtime/ephemeral-vm-recipes/ephemeral-vm-recipe-timeouts.ts`
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Map, Value, json};

/// The most recipes that one file is read for.
const MOST_RECIPES: usize = 256;

/// The longest time a step can be given.
const MOST_SECONDS: u64 = 24 * 60 * 60;

/// How much of each stream of a step is kept, its end.
const KEPT: usize = 1024 * 1024;

/// How long a step that ran out of time has to end before it is killed.
const GRACE: Duration = Duration::from_secs(5);

const ID_RULE: &str = "Use 1-64 lowercase letters, numbers, dots, underscores, or hyphens, starting with a letter or number.";

/// What a step of a recipe is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Create,
    Suspend,
    Resume,
    Destroy,
}

impl Mode {
    const ALL: [Self; 4] = [Self::Create, Self::Suspend, Self::Resume, Self::Destroy];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Suspend => "suspend",
            Self::Resume => "resume",
            Self::Destroy => "destroy",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    pub create: String,
    pub description: Option<String>,
    /// `checkoutMode: provisioned-root`: the recipe brings the checkout itself.
    pub provisioned_root: bool,
    pub suspend: Option<String>,
    pub resume: Option<String>,
    pub destroy: Option<String>,
    /// `destroy: none`.
    pub destroy_disabled: bool,
    /// `timeoutSeconds` of each [`Mode`]; without one a step has no limit.
    timeouts: [Option<u64>; 4],
    /// The variables besides the basic ones that the scripts get; all of them without a list.
    pub pass_env: Option<Vec<String>>,
}

impl Recipe {
    #[must_use]
    pub fn timeout(&self, mode: Mode) -> Option<Duration> {
        self.timeouts[mode as usize].map(Duration::from_secs)
    }

    const fn schema_version(&self) -> u8 {
        if self.provisioned_root { 2 } else { 1 }
    }
}

/// What is wrong with an entry of `environmentRecipes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub recipe: Option<String>,
    pub field: Option<&'static str>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recipes {
    pub recipes: Vec<Recipe>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Recipes {
    /// The recipes of the text of an `orca.yaml`.
    ///
    /// # Errors
    ///
    /// When it is not YAML.
    pub fn read_text(yaml: &str) -> Result<Self, String> {
        // `n`, `yes` and the like are text, as in Orca's YAML.
        let options = serde_saphyr::options! { strict_booleans: true };
        let root: Value = serde_saphyr::from_str_with_options(yaml, options)
            .map_err(|error| error.to_string())?;
        Ok(Self::of(root.get("environmentRecipes")))
    }

    fn of(value: Option<&Value>) -> Self {
        let mut found = Self::default();
        let Some(entries) = value.and_then(Value::as_array) else {
            return found;
        };
        if entries.len() > MOST_RECIPES {
            found.diagnostics.push(Diagnostic {
                recipe: None,
                field: None,
                message: format!("At most {MOST_RECIPES} environment recipes are supported."),
            });
            return found;
        }
        for entry in entries {
            if let Some(recipe) = found.one(entry) {
                found.recipes.push(recipe);
            }
        }
        found
    }

    fn one(&mut self, entry: &Value) -> Option<Recipe> {
        let mut say = |recipe: Option<&str>, field: Option<&'static str>, message: String| {
            self.diagnostics.push(Diagnostic {
                recipe: recipe.map(str::to_owned),
                field,
                message,
            });
        };
        let Some(record) = entry.as_object() else {
            say(None, None, "Recipe entry must be a mapping.".to_owned());
            return None;
        };
        let text = |key: &str| {
            let text = record.get(key)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let Some(id) = text("id") else {
            say(None, Some("id"), "Recipe id is required.".to_owned());
            return None;
        };
        if !valid_id(&id) {
            let message = format!("Invalid recipe id \"{id}\". {ID_RULE}");
            say(Some(&id), Some("id"), message);
            return None;
        }
        if self.recipes.iter().any(|recipe| recipe.id == id) {
            let message = format!("Duplicate recipe id \"{id}\". Recipe ids must be unique.");
            say(Some(&id), Some("id"), message);
            return None;
        }
        let Some(name) = text("name") else {
            let message = format!("Recipe \"{id}\" is missing name.");
            say(Some(&id), Some("name"), message);
            return None;
        };
        let Some(create) = text("create").or_else(|| text("command")) else {
            let message = format!("Recipe \"{id}\" is missing create.");
            say(Some(&id), Some("create"), message);
            return None;
        };
        let checkout = text("checkoutMode");
        if !matches!(
            checkout.as_deref(),
            None | Some("orca-worktree" | "provisioned-root")
        ) {
            let message = format!(
                "Recipe \"{id}\" checkoutMode must be \"orca-worktree\" or \"provisioned-root\"."
            );
            say(Some(&id), Some("checkoutMode"), message);
            return None;
        }
        let destroy = text("destroy").or_else(|| text("cleanup"));
        let destroy_disabled = destroy.as_deref() == Some("none");
        // A bad limit does not hide the recipe; its steps stay unlimited.
        let timeouts = timeouts(record.get("timeoutSeconds")).unwrap_or_else(|why| {
            let message = format!("Recipe \"{id}\" {why} Steps keep no time limit.");
            say(Some(&id), Some("timeoutSeconds"), message);
            [None; 4]
        });
        // A typo must not widen the environment back to everything.
        let pass_env = record.get("passEnv").map(|value| {
            pass_env(value).unwrap_or_else(|| {
                let message = format!(
                    "Recipe \"{id}\" passEnv must be a list of environment variable names (a trailing * matches a prefix). Scripts only receive basic variables until it is fixed."
                );
                say(Some(&id), Some("passEnv"), message);
                Vec::new()
            })
        });
        Some(Recipe {
            name,
            create,
            description: text("description"),
            provisioned_root: checkout.as_deref() == Some("provisioned-root"),
            suspend: text("suspend"),
            resume: text("resume"),
            destroy: destroy.filter(|_| !destroy_disabled),
            destroy_disabled,
            timeouts,
            pass_env,
            id,
        })
    }
}

fn valid_id(id: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    id.len() <= 64 && id.starts_with(plain) && id.chars().all(|c| plain(c) || "._-".contains(c))
}

fn timeouts(value: Option<&Value>) -> Result<[Option<u64>; 4], String> {
    let seconds = |value: &Value, field: &str| {
        value
            .as_u64()
            .filter(|seconds| (1..=MOST_SECONDS).contains(seconds))
            .ok_or_else(|| {
                format!("{field} must be a whole number of seconds from 1 to {MOST_SECONDS}.")
            })
    };
    match value {
        None | Some(Value::Null) => Ok([None; 4]),
        Some(value @ Value::Number(_)) => Ok([Some(seconds(value, "timeoutSeconds")?); 4]),
        Some(Value::Object(map)) => {
            let mut found = [None; 4];
            for (key, value) in map {
                let Some(mode) = Mode::ALL.into_iter().find(|mode| mode.name() == key) else {
                    return Err(format!(
                        "timeoutSeconds.{key} is not a lifecycle step; use create, suspend, resume, or destroy."
                    ));
                };
                found[mode as usize] = Some(seconds(value, &format!("timeoutSeconds.{key}"))?);
            }
            Ok(found)
        }
        Some(_) => Err(
            "timeoutSeconds must be a number or a map of create/suspend/resume/destroy.".to_owned(),
        ),
    }
}

fn pass_env(value: &Value) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for entry in value.as_array()? {
        let name = entry.as_str()?.trim();
        let body = name.strip_suffix('*').unwrap_or(name);
        let valid = body.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && body
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_()".contains(c));
        if !valid {
            return None;
        }
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    Some(names)
}

/// The variables that every recipe keeps even with `passEnv`, so shells and command line tools still start.
const BASE_ENV: [&str; 17] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
];

/// Whether a variable of orcxide reaches the scripts of a recipe with this `passEnv`.
fn passed(name: &str, pass_env: Option<&[String]>) -> bool {
    let Some(list) = pass_env else {
        return true;
    };
    BASE_ENV.contains(&name)
        || name == "XDG_RUNTIME_DIR"
        || name.starts_with("LC_")
        || list.iter().any(|entry| {
            entry
                .strip_suffix('*')
                .map_or_else(|| name == entry, |prefix| name.starts_with(prefix))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub status: CheckStatus,
    pub message: String,
    pub remediation: Option<String>,
}

impl Check {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        status: CheckStatus,
        message: impl Into<String>,
        remediation: Option<&str>,
    ) -> Self {
        Self {
            id: id.into(),
            status,
            message: message.into(),
            remediation: remediation.map(str::to_owned),
        }
    }
}

/// The checks of the recipe `id` of the `orca.yaml` in `repository` that run nothing, and the recipe if all of
/// them let it be run.
#[must_use]
pub fn doctor(repository: &Path, id: &str) -> (Vec<Check>, Option<Recipe>) {
    use CheckStatus::{Fail, Pass, Warn};
    if !repository.is_dir() {
        let message = format!(
            "Repo path does not exist or is not a directory: {}",
            repository.display()
        );
        let next = Some("Pass the local repo that contains orca.yaml.");
        return (vec![Check::new("repo.path", Fail, message, next)], None);
    }
    let file = repository.join("orca.yaml");
    let text = match std::fs::metadata(&file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let message = format!("No orca.yaml found at {}", file.display());
            let next = Some("Add environmentRecipes to the repo orca.yaml.");
            return (
                vec![Check::new("orca_yaml.exists", Fail, message, next)],
                None,
            );
        }
        Ok(found) if found.len() <= crate::CONFIG_LIMIT => std::fs::read_to_string(&file).ok(),
        _ => None,
    };
    let Some(found) = text.and_then(|text| Recipes::read_text(&text).ok()) else {
        let message = "orca.yaml could not be parsed.";
        return (
            vec![Check::new("orca_yaml.parse", Fail, message, None)],
            None,
        );
    };
    let mut checks = vec![Check::new(
        "orca_yaml.parse",
        Pass,
        "orca.yaml parsed successfully.",
        None,
    )];
    for said in found
        .diagnostics
        .iter()
        .filter(|d| d.recipe.as_deref() == Some(id))
    {
        let check = format!("orca_yaml.recipe.{}", said.field.unwrap_or("entry"));
        checks.push(Check::new(check, Warn, said.message.clone(), None));
    }
    let Some(recipe) = found.recipes.into_iter().find(|recipe| recipe.id == id) else {
        let message = format!("Recipe \"{id}\" was not found in environmentRecipes.");
        let next = Some("Check the recipe id or add it to environmentRecipes.");
        checks.push(Check::new("recipe.exists", Fail, message, next));
        return (checks, None);
    };
    let message = format!("Found recipe \"{}\".", recipe.name);
    checks.push(Check::new("recipe.exists", Pass, message, None));
    checks.push(command_check(repository, &recipe.create, "recipe.create"));
    if recipe.destroy_disabled {
        let next = Some("Only use destroy: none when provider resources are cleaned up elsewhere.");
        let message = "Destroy is explicitly disabled.";
        checks.push(Check::new("recipe.destroy", Warn, message, next));
    } else if let Some(destroy) = &recipe.destroy {
        checks.push(command_check(repository, destroy, "recipe.destroy"));
    } else {
        let next = Some("Add destroy or explicitly set destroy: none.");
        let message = "No destroy action is configured.";
        checks.push(Check::new("recipe.destroy", Warn, message, next));
    }
    if let Some(suspend) = &recipe.suspend {
        checks.push(command_check(repository, suspend, "recipe.suspend"));
    }
    if let Some(resume) = &recipe.resume {
        checks.push(command_check(repository, resume, "recipe.resume"));
    }
    // Both or neither, so that a suspended workspace can always wake.
    if recipe.suspend.is_some() != recipe.resume.is_some() {
        let next = Some("Define both so a suspended workspace can be resumed, or neither.");
        let message = "Recipe defines only one of suspend/resume.";
        checks.push(Check::new(
            "recipe.suspend_resume_pairing",
            Warn,
            message,
            next,
        ));
    }
    let runs = checks.iter().all(|check| check.status != Fail);
    (checks, runs.then_some(recipe))
}

/// The first word of a command, which may be quoted.
fn first_word(command: &str) -> Option<&str> {
    let command = command.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = command.strip_prefix(quote)
            && let Some((word, _)) = rest.split_once(quote)
            && !word.is_empty()
        {
            return Some(word);
        }
    }
    command.split_whitespace().next()
}

fn command_check(repository: &Path, command: &str, id: &str) -> Check {
    use CheckStatus::{Fail, Pass, Warn};
    let Some(program) = first_word(command) else {
        let next = Some("Set a repo-relative command path.");
        return Check::new(id, Fail, "Command is empty.", next);
    };
    if Path::new(program).is_absolute() {
        let message = format!("Command uses an absolute path: {program}");
        let next = Some("Prefer a repo-relative script so the recipe works across machines.");
        return Check::new(id, Warn, message, next);
    }
    if !program.starts_with("./") {
        let message = format!("Command is not a repo-relative path: {program}");
        let next = Some("Use a repo-relative script such as ./scripts/orca-vm/start.sh.");
        return Check::new(id, Warn, message, next);
    }
    let Ok(found) = std::fs::metadata(repository.join(program)) else {
        let message = format!("Command path does not exist: {program}");
        let next = Some("Create the script or update the recipe command path.");
        return Check::new(id, Fail, message, next);
    };
    if found.permissions().mode() & 0o111 == 0 {
        let message = format!("Command exists but is not executable: {program}");
        let next = Some("Make it executable: chmod +x (git: git update-index --chmod=+x).");
        return Check::new(id, Warn, message, next);
    }
    Check::new(id, Pass, format!("Command path exists: {program}"), None)
}

/// What a step printed and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    pub stdout: String,
    pub stderr: String,
    /// None when a signal ended it or its time ran out.
    pub exit: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
}

/// One run of a recipe: what its scripts are told about it.
#[derive(Debug, Clone)]
pub struct Run {
    pub recipe: Recipe,
    pub repository: PathBuf,
    /// The same for every step of one environment.
    pub instance: String,
}

impl Run {
    #[must_use]
    pub fn new(recipe: Recipe, repository: PathBuf) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let instance = format!("orca-{now:x}-{}", std::process::id());
        Self {
            recipe,
            repository,
            instance,
        }
    }

    /// Run `command` as the step `mode`, with `input` on its standard input.
    ///
    /// # Errors
    ///
    /// When it cannot be started or waited for.
    pub fn step(&self, mode: Mode, command: &str, input: &str) -> io::Result<Ran> {
        let recipe = &self.recipe;
        let limit = recipe.timeout(mode);
        let mut process = Command::new("/bin/sh");
        process
            .args(["-c", command])
            .current_dir(&self.repository)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if recipe.pass_env.is_some() {
            process
                .env_clear()
                .envs(std::env::vars_os().filter(|(name, _)| {
                    name.to_str()
                        .is_some_and(|name| passed(name, recipe.pass_env.as_deref()))
                }));
        }
        process
            .env("ORCA_VM_MODE", mode.name())
            .env("ORCA_VM_INSTANCE_ID", &self.instance)
            .env("ORCA_RECIPE_ID", &recipe.id)
            .env("ORCA_PROJECT_ID", "")
            .env("ORCA_WORKSPACE_ID", "")
            .env("ORCA_WORKSPACE_NAME", "")
            .env("ORCA_REPO_PATH", &self.repository)
            .env("ORCA_REPO_URL", "")
            .env("ORCA_REPO_BRANCH", "")
            .env("ORCA_REPO_REF", "")
            .env("ORCA_REPO_REF_HEAD", "")
            .env(
                "ORCA_RECIPE_RESULT_SCHEMA_VERSION",
                recipe.schema_version().to_string(),
            )
            .env("ORCA_VERSION", "");
        // A step with a limit is stopped with what it started. Without one it stays where an interrupt of the
        // terminal reaches it.
        if limit.is_some() {
            process.process_group(0);
        }
        let mut child = process.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            let input = input.to_owned();
            // A script need not read what it is given.
            thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
        }
        let stdout = child.stdout.take().map(|pipe| thread::spawn(|| tail(pipe)));
        let stderr = child.stderr.take().map(|pipe| thread::spawn(|| tail(pipe)));
        let (status, timed_out) = wait(&mut child, limit)?;
        let said = |reader: Option<thread::JoinHandle<String>>| {
            reader
                .and_then(|reader| reader.join().ok())
                .unwrap_or_default()
        };
        Ok(Ran {
            stdout: said(stdout),
            stderr: said(stderr),
            exit: status.code().filter(|_| !timed_out),
            signal: status.signal().filter(|_| !timed_out),
            timed_out,
        })
    }

    /// The input of the steps after `create`.
    #[must_use]
    pub fn payload(&self, mode: Mode, result: Option<&Value>) -> String {
        let mut payload = json!({"schemaVersion": 1, "mode": mode.name(),
            "recipeId": self.recipe.id, "instanceId": self.instance});
        if let Some(result) = result {
            payload["recipeResult"] = result.clone();
        }
        format!("{payload}\n")
    }
}

/// The last [`KEPT`] bytes of what a pipe brings.
fn tail(mut pipe: impl Read) -> String {
    let mut kept = Vec::new();
    let mut buffer = [0; 8192];
    while let Ok(read @ 1..) = pipe.read(&mut buffer) {
        kept.extend_from_slice(&buffer[..read]);
        if kept.len() > 2 * KEPT {
            kept.drain(..kept.len() - KEPT);
        }
    }
    let mut start = kept.len().saturating_sub(KEPT);
    while start < kept.len() && kept[start] & 0xc0 == 0x80 {
        start += 1;
    }
    String::from_utf8_lossy(&kept[start..]).into_owned()
}

/// Wait for a step, and stop one that takes longer than `limit`, which leads its process group.
fn wait(
    child: &mut Child,
    limit: Option<Duration>,
) -> io::Result<(std::process::ExitStatus, bool)> {
    let Some(limit) = limit else {
        return Ok((child.wait()?, false));
    };
    let group = Pid::from_child(child);
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, false));
        }
        if Instant::now() >= end {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = kill_process_group(group, Signal::TERM);
    let end = Instant::now() + GRACE;
    while child.try_wait()?.is_none() && Instant::now() < end {
        thread::sleep(Duration::from_millis(20));
    }
    let _ = kill_process_group(group, Signal::KILL);
    Ok((child.wait()?, true))
}

/// The environment that a `create` step printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provisioned {
    /// Whether it is reached over SSH; the other kind is a server of Orca.
    pub ssh: bool,
    pub project_root: String,
    pub provisioned_root: bool,
    /// The whole answer, as it is handed back to the later steps.
    pub result: Value,
}

/// Read the answer of a `create` step of `recipe`.
///
/// # Errors
///
/// What is wrong with it.
pub fn result(recipe: &Recipe, stdout: &str) -> Result<Provisioned, String> {
    let text = stdout.trim();
    if text.is_empty() {
        return Err("Recipe produced no JSON result.".to_owned());
    }
    let Ok(value @ Value::Object(_)) = serde_json::from_str::<Value>(text) else {
        return Err("Recipe stdout must be one JSON object.".to_owned());
    };
    let map = value.as_object().ok_or("Invalid recipe result.")?;
    let invalid = || "Invalid recipe result.".to_owned();
    let version = map.get("schemaVersion").and_then(Value::as_u64);
    let provisioned_root = match version {
        Some(1) if !map.contains_key("checkoutMode") => false,
        Some(2) if map.get("checkoutMode") == Some(&json!("provisioned-root")) => true,
        _ => return Err(invalid()),
    };
    let only = |map: &Map<String, Value>, known: &[&str]| {
        map.keys().all(|key| known.contains(&key.as_str()))
    };

    if map.get("userData").is_some_and(|data| !data.is_object()) {
        return Err(invalid());
    }
    let (ssh, root) = match map.get("connection") {
        Some(Value::Object(connection)) => {
            if !only(
                map,
                &["schemaVersion", "checkoutMode", "connection", "userData"],
            ) {
                return Err(invalid());
            }
            let ssh = match connection.get("type").and_then(Value::as_str) {
                Some("ssh") => {
                    let target = connection.get("target").and_then(Value::as_object);
                    let target = target.ok_or_else(invalid)?;
                    let port = target.get("port").and_then(Value::as_u64);
                    let fine = only(connection, &["type", "target", "projectRoot"])
                        && filled(target.get("label")).is_some()
                        && filled(target.get("host")).is_some()
                        && port.is_some_and(|port| (1..=65535).contains(&port))
                        && target.get("username").is_some_and(Value::is_string);
                    if !fine {
                        return Err(invalid());
                    }
                    true
                }
                Some("orca-server")
                    if only(connection, &["type", "pairingCode", "projectRoot"])
                        && filled(connection.get("pairingCode")).is_some() =>
                {
                    false
                }
                _ => return Err(invalid()),
            };
            (ssh, filled(connection.get("projectRoot")))
        }
        // The first form of the answer, which is always a server of Orca.
        None if only(
            map,
            &[
                "schemaVersion",
                "checkoutMode",
                "pairingCode",
                "projectRoot",
                "userData",
            ],
        ) && filled(map.get("pairingCode")).is_some() =>
        {
            (false, filled(map.get("projectRoot")))
        }
        _ => return Err(invalid()),
    };
    let root = root.ok_or_else(invalid)?;
    if !root.starts_with('/') {
        return Err("Recipe result projectRoot must be an absolute runtime path.".to_owned());
    }
    if provisioned_root != recipe.provisioned_root {
        return Err(if recipe.provisioned_root {
            "Provisioned-root recipes must return schemaVersion 2 with checkoutMode \"provisioned-root\"."
        } else {
            "Recipe result requests provisioned-root checkout, but the recipe is not configured for it."
        }
        .to_owned());
    }
    Ok(Provisioned {
        ssh,
        project_root: root.to_owned(),
        provisioned_root,
        result: value,
    })
}

/// The text of a value, when it is a string with something in it.
fn filled(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|said| !said.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(yaml: &str) -> (Option<Recipe>, Vec<String>) {
        let mut found = Recipes::read_text(yaml).expect("YAML");
        let said = found.diagnostics.into_iter().map(|d| d.message).collect();
        (found.recipes.pop(), said)
    }

    #[test]
    fn recipes_are_read_as_orca_reads_them() {
        let (recipe, said) = one(
            "environmentRecipes:\n  - id: box\n    name: A box\n    command: ./up.sh\n    cleanup: none\n    timeoutSeconds: {create: 9}\n    passEnv: [CLOUD_*]\n",
        );
        let recipe = recipe.expect("read");
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(
            (recipe.create.as_str(), recipe.destroy_disabled),
            ("./up.sh", true)
        );
        assert_eq!(recipe.timeout(Mode::Create), Some(Duration::from_secs(9)));
        assert_eq!(recipe.timeout(Mode::Destroy), None);
        assert!(passed("CLOUD_KEY", recipe.pass_env.as_deref()));
        assert!(passed("PATH", recipe.pass_env.as_deref()));
        assert!(!passed("OTHER", recipe.pass_env.as_deref()));

        // A bad list of variables gives the basic ones only, not all of them.
        let (recipe, said) = one(
            "environmentRecipes:\n  - {id: box, name: n, create: c, passEnv: yes, timeoutSeconds: 0}\n",
        );
        let recipe = recipe.expect("read");
        assert_eq!(recipe.pass_env.as_deref(), Some(&[][..]));
        assert_eq!(recipe.timeout(Mode::Create), None);
        assert_eq!(said.len(), 2);

        let (recipe, said) = one("environmentRecipes:\n  - {id: Box, name: n, create: c}\n");
        assert!(recipe.is_none());
        assert!(
            said[0].starts_with("Invalid recipe id \"Box\"."),
            "{said:?}"
        );
    }

    #[test]
    fn the_answer_of_a_recipe_is_checked() {
        let recipe = Recipe::default();
        let ssh = r#"{"schemaVersion":1,"connection":{"type":"ssh","projectRoot":"/w",
            "target":{"label":"b","host":"h","port":22,"username":"u"}}}"#;
        let found = result(&recipe, ssh).expect("good");
        assert!(found.ssh);
        assert_eq!(found.project_root, "/w");
        let why = |text: &str| result(&recipe, text).expect_err("bad");
        assert_eq!(why(""), "Recipe produced no JSON result.");
        assert_eq!(why("[1]"), "Recipe stdout must be one JSON object.");
        assert_eq!(why(&ssh.replace("22", "0")), "Invalid recipe result.");
        assert_eq!(
            why(&ssh.replace("/w", "w")),
            "Recipe result projectRoot must be an absolute runtime path."
        );
        let rooted = Recipe {
            provisioned_root: true,
            ..Recipe::default()
        };
        assert!(
            result(&rooted, ssh)
                .expect_err("mode")
                .starts_with("Provisioned-root")
        );
    }

    #[test]
    fn a_step_gets_what_it_is_told_and_is_stopped_at_its_limit() {
        let recipe = Recipe {
            id: "box".to_owned(),
            ..Recipe::default()
        };
        let run = Run::new(recipe, std::env::temp_dir());
        let ran = run
            .step(
                Mode::Destroy,
                r#"printf '%s %s ' "$ORCA_VM_MODE" "$ORCA_RECIPE_ID"; cat; echo no >&2; exit 3"#,
                "in",
            )
            .expect("runs");
        assert_eq!(ran.stdout, "destroy box in");
        assert_eq!((ran.stderr.as_str(), ran.exit), ("no\n", Some(3)));

        let mut slow = run;
        slow.recipe.timeouts = [Some(1); 4];
        let started = Instant::now();
        let ran = slow
            .step(Mode::Create, "sleep 60 & wait", "")
            .expect("runs");
        assert!(ran.timed_out);
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
