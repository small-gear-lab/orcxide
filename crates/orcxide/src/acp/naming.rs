// Chat titles written by Antigravity follow Orca (https://github.com/stablyai/orca), commit b776a4d281:
//   src/main/acp/text-task/acp-text-task-launch.ts
//   src/main/antigravity/chat/antigravity-chat-naming-home.ts
//   src/main/antigravity/orca-home/antigravity-agy-orca-home.ts
//   src/main/antigravity/login/agy-login-copy.ts
//   src/main/antigravity/login/agy-non-google-auth.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One question to `agy acp`, asked on a home of its own, so that it lands in no history that anyone reads. The home
//! holds a copy of the sign-in of `agy` and is removed when `agy` has ended.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orcxide_core::Agy;
use serde_json::Value;

/// Under the folder of orcxide's data.
const HOMES: &str = "acp-text-task-homes/antigravity";
const APP: &str = "antigravity-acp";
const LIMIT: Duration = Duration::from_secs(60);
const SETTINGS_MAX: u64 = 1024 * 1024;

/// Who is asked, and where.
#[derive(Clone)]
pub struct Task {
    /// `agy` and what starts its protocol.
    pub command: Vec<String>,
    pub variables: BTreeMap<String, String>,
    /// The sign-in of the user.
    pub agy: Agy,
    /// The folder of orcxide's data.
    pub data: PathBuf,
    /// The settings that an administrator of the computer sets.
    pub admin: PathBuf,
}

/// A run home, removed with all that `agy` kept there.
struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn private_folder(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
}

/// Remove the homes that a run left behind, as after a crash: each may hold a copy of a sign-in.
pub fn sweep(data: &Path) {
    let root = data.join(HOMES);
    // Nothing is removed through a link.
    if fs::symlink_metadata(&root).is_ok_and(|entry| !entry.is_dir()) {
        return;
    }
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let owner = name
            .to_str()
            .and_then(|name| name.strip_prefix("run-")?.split('-').next())
            .and_then(|pid| pid.parse::<u32>().ok());
        // The home of a process that lives is in use.
        if owner.is_some_and(|pid| !Path::new(&format!("/proc/{pid}")).exists()) {
            if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                let _ = fs::remove_file(entry.path());
            } else {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// A file of settings: none where there is no file, and an error where it cannot be understood.
fn settings(path: &Path) -> Result<Option<Value>, ()> {
    match fs::metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(found) if found.is_file() && found.len() <= SETTINGS_MAX => {}
        _ => return Err(()),
    }
    let text = fs::read_to_string(path).map_err(drop)?;
    let read: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(drop)?;
    read.is_object().then_some(Some(read)).ok_or(())
}

/// A key of `value`, in any case.
fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let object = value.as_object()?;
    object.get(key).or_else(|| {
        let mut found = object.iter();
        found
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value)
    })
}

fn said(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

impl Task {
    /// Whether `agy` signs in with a Google account as things are set: a title is never asked for with a sign-in that
    /// its owner did not choose, and no gateway is passed by.
    fn google(&self) -> bool {
        let set = |name: &str| {
            let own = self.variables.get(name).cloned();
            let value = own.or_else(|| std::env::var(name).ok());
            value.is_some_and(|value| !value.trim().is_empty())
        };
        if set("AGY_LLM_GATEWAY_URL") || set("AGY_ADC_AUTH") {
            return false;
        }
        let gemini = self.agy.home.join(".gemini");
        let (Ok(own), Ok(config), Ok(admin)) = (
            settings(&gemini.join("antigravity-cli/settings.json")),
            settings(&gemini.join("config/config.json")),
            settings(&self.admin),
        ) else {
            return false;
        };
        let other = own.as_ref().is_some_and(|own| {
            let provider = field(own, "modelProvider");
            let kind = field(own, "auth").and_then(|auth| field(auth, "type"));
            let kind = kind.and_then(Value::as_str).map_or("", str::trim);
            said(provider)
                || provider.is_some_and(|p| p.is_object() || p == &Value::Bool(true))
                || !matches!(kind, "" | "oauth-personal" | "oauth-business")
        });
        let gateway =
            |file: &Option<Value>| file.as_ref().and_then(|f| field(f, "gateway")).cloned();
        let (admin, config) = (gateway(&admin), gateway(&config));
        let enabled = |g: &Option<Value>| {
            g.as_ref()
                .and_then(|g| field(g, "enabled"))
                .and_then(Value::as_bool)
        };
        let url = |g: &Option<Value>| {
            g.as_ref()
                .is_some_and(|g| said(field(g, "url")) || said(field(g, "baseUrl")))
        };
        let routed = (enabled(&admin).or_else(|| enabled(&config)) != Some(false)
            && (url(&admin) || url(&config)))
            || (enabled(&admin) != Some(false) && url(&admin));
        !other && !routed
    }

    /// Make the home of one run, with the sign-in of `login`.
    fn home(&self, login: &[PathBuf]) -> io::Result<Home> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let name = format!("run-{}-{}", std::process::id(), now.as_nanos());
        let root = self.data.join(HOMES);
        private_folder(&root)?;
        // A home made through a link would hold the copy of the sign-in elsewhere.
        if !fs::symlink_metadata(&root)?.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        let home = Home(root.join(name));
        let app = home.0.join(APP);
        private_folder(&app)?;
        private_folder(&home.0.join("work"))?;
        fs::write(
            app.join("settings.json"),
            r#"{"auth":{"type":"oauth-personal"}}"#,
        )?;
        for file in login {
            let contents = fs::read(file)?;
            let Some(name) = file.file_name() else {
                continue;
            };
            let mut copy = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(app.join(name))?;
            io::Write::write_all(&mut copy, &contents)?;
        }
        Ok(home)
    }

    /// What `agy` answers to `prompt`; none where it is not to be asked.
    ///
    /// # Errors
    ///
    /// Why it did not answer.
    pub fn ask(&self, search: &OsStr, prompt: &str) -> Result<Option<String>, String> {
        sweep(&self.data);
        if !self.google() {
            return Ok(None);
        }
        let Some(login) = self.agy.naming_login()? else {
            return Ok(None);
        };
        let home = self.home(&login).map_err(|error| error.to_string())?;
        let folder = home.0.to_string_lossy().into_owned();
        let mut command = self.command.clone();
        command.extend(["--gemini-dir", &folder, "--app-data-dir", APP].map(str::to_owned));
        let mut variables = self.variables.clone();
        variables.insert("GEMINI_HOME".to_owned(), folder);
        let work = home.0.join("work");
        super::probe::ask_once(&command, &variables, search, &work, prompt, LIMIT).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    const AGY: &str = r#"#!/bin/sh
printf '%s\n' "$*" "$GEMINI_HOME" > "$OUT/started"
stat -c %a "$GEMINI_HOME"/antigravity-acp/antigravity-oauth-token > "$OUT/mode"
cp "$GEMINI_HOME"/antigravity-acp/settings.json "$OUT/settings"
read -r line
echo '{"id":1,"result":{}}'
read -r line
echo '{"id":2,"result":{"sessionId":"s"}}'
read -r line
printf '%s\n' "$line" > "$OUT/asked"
echo '{"id":7,"method":"session/request_permission","params":{}}'
read -r line
printf '%s\n' "$line" > "$OUT/denied"
echo '{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Fix the "}}}}'
echo '{"method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"build"}}}}'
echo '{"id":3,"result":{"stopReason":"end_turn"}}'
"#;

    #[test]
    fn a_title_is_asked_for_on_a_home_of_its_own_that_goes_with_it() {
        let root = std::env::temp_dir().join(format!("orcxide-agy-naming-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (user, data) = (root.join("user"), root.join("data"));
        let cli = user.join(".gemini/antigravity-cli");
        fs::create_dir_all(&cli).expect("directory");
        crate::stand_in::write(root.join("agy"), AGY);
        let task = Task {
            command: vec![
                root.join("agy").to_string_lossy().into_owned(),
                "acp".to_owned(),
            ],
            variables: [("OUT".to_owned(), root.to_string_lossy().into_owned())].into(),
            agy: Agy {
                home: user,
                vault: root.join("vault"),
                tools: orcxide_core::SecretTools::default(),
                unified_allowed: true,
                file_store: true,
            },
            data: data.clone(),
            admin: root.join("admin_settings.json"),
        };
        let ask = || task.ask(OsStr::new("/usr/bin:/bin"), "name this");
        // Without a sign-in nothing is started.
        assert_eq!(ask(), Ok(None));
        fs::write(cli.join("antigravity-oauth-token"), r#"{"token":"x"}"#).expect("login");
        // Nor when `agy` is set to sign in another way.
        fs::write(
            cli.join("settings.json"),
            r#"{"auth":{"type":"gemini-api-key"}}"#,
        )
        .expect("set");
        assert_eq!(ask(), Ok(None));
        assert!(!root.join("started").exists());
        fs::remove_file(cli.join("settings.json")).expect("removed");
        assert_eq!(ask(), Ok(Some("Fix the build".to_owned())));
        let read = |name: &str| fs::read_to_string(root.join(name)).expect("written");
        let started = read("started");
        let home = started.lines().nth(1).expect("home");
        assert!(started.starts_with(&format!(
            "acp --gemini-dir {home} --app-data-dir antigravity-acp"
        )));
        assert_eq!(read("mode").trim(), "600");
        assert!(read("settings").contains("oauth-personal"));
        assert!(read("asked").contains("name this"));
        assert!(read("denied").contains("cancelled"));
        assert!(!Path::new(home).exists());
        let _ = fs::set_permissions(&root, fs::Permissions::from_mode(0o700));
        // A home whose process is gone is swept; one of a living process stays.
        let homes = data.join(HOMES);
        let (gone, mine) = (homes.join("run-4294967294-1"), homes.join("run-1-1"));
        fs::create_dir_all(&gone).expect("directory");
        fs::create_dir_all(&mine).expect("directory");
        sweep(&data);
        assert!(!gone.exists() && mine.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
