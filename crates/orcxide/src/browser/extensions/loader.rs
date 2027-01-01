//! Loading the extensions of a profile into its browser. A Chromium takes them only over its debugging pipe
//! (`Extensions.loadUnpacked`, with `--enable-unsafe-extension-debugging`), and ends when that pipe closes, so the
//! guard of the browser holds it for as long as the browser runs. What is loaded this way is not kept by the browser,
//! so each is loaded at every start; what it saved stays in the profile.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{FAILED, list};

/// How long the browser is given to answer.
const ANSWER: Duration = Duration::from_secs(30);

/// The command that starts `program` with the pipe on its file descriptors 3 and 4, which are its input and output
/// here. The shell does what this program may not: it moves them to those numbers.
pub fn command(program: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#])
        .arg(program)
        .args([
            "--remote-debugging-pipe",
            "--enable-unsafe-extension-debugging",
        ]);
    command
}

/// The pipe of a browser, and what was loaded over it.
pub struct Loader {
    profile: PathBuf,
    input: ChildStdin,
    answers: Receiver<Value>,
    asked: u64,
    /// How long each answer is waited for: [`ANSWER`], and longer in the test.
    patience: Duration,
    /// The directory of each extension that was asked for, and how often it was to be read again, by its id.
    loaded: BTreeMap<String, (PathBuf, u32)>,
}

impl Loader {
    /// Take the pipe of `browser`, which was started by [`command`] with both ends piped.
    pub fn of(browser: &mut Child, profile: &Path) -> Option<Self> {
        let input = browser.stdin.take()?;
        let output = browser.stdout.take()?;
        let (send, answers) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = BufReader::new(output);
            let mut message = Vec::new();
            // Read to the end, also what nobody waits for: a full pipe would stop the browser.
            while output
                .read_until(0, &mut message)
                .is_ok_and(|read| read > 0)
            {
                message.pop();
                if let Ok(value) = serde_json::from_slice(&message) {
                    let _ = send.send(value);
                }
                message.clear();
            }
        });
        Some(Self {
            profile: profile.to_owned(),
            input,
            answers,
            asked: 0,
            patience: ANSWER,
            loaded: BTreeMap::new(),
        })
    }

    /// Give the two ends to the command.
    pub fn piped(command: &mut Command) -> &mut Command {
        command.stdin(Stdio::piped()).stdout(Stdio::piped())
    }

    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        self.asked += 1;
        let mut message = json!({ "id": self.asked, "method": method, "params": params })
            .to_string()
            .into_bytes();
        message.push(0);
        self.input
            .write_all(&message)
            .and_then(|()| self.input.flush())
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + self.patience;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let answer = self
                .answers
                .recv_timeout(left)
                .map_err(|error| error.to_string())?;
            if answer["id"].as_u64() == Some(self.asked) {
                return answer["error"]["message"].as_str().map_or_else(
                    || Ok(answer["result"].clone()),
                    |error| Err(error.to_owned()),
                );
            }
        }
    }

    /// Load what was turned on since the last time, and take out what no longer is.
    pub fn bring_up_to_date(&mut self) {
        let wanted: BTreeMap<String, (PathBuf, u32)> = list(&self.profile)
            .into_iter()
            .filter(|extension| extension.enabled)
            .map(|extension| (extension.id, (extension.path, extension.reloaded)))
            .collect();
        if wanted == self.loaded {
            return;
        }
        let mut failed = super::failures(&self.profile);
        let gone: Vec<String> = self
            .loaded
            .iter()
            .filter(|(id, held)| wanted.get(*id) != Some(held))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            // One that did not load is not there to take out.
            let _ = self.call("Extensions.uninstall", &json!({ "id": id }));
            self.loaded.remove(&id);
        }
        for (id, held) in &wanted {
            if self.loaded.contains_key(id) {
                continue;
            }
            match self.call("Extensions.loadUnpacked", &json!({ "path": held.0 })) {
                Ok(_) => failed.remove(id),
                Err(error) => failed.insert(id.clone(), error),
            };
            self.loaded.insert(id.clone(), held.clone());
        }
        let listed: BTreeSet<&String> = wanted.keys().collect();
        failed.retain(|id, _| listed.contains(id));
        if let Ok(text) = serde_json::to_vec(&failed) {
            // Without it the settings say nothing of why.
            let _ = std::fs::write(self.profile.join(FAILED), text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::import::sources::tests::scratch;

    /// How long the test waits for the browser.
    const PATIENCE: Duration = Duration::from_secs(300);

    /// The ids and the names of what the browser at the other end of the pipe has loaded.
    fn loaded(loader: &mut Loader) -> Vec<(String, String)> {
        let answer = loader
            .call("Extensions.getExtensions", &json!({}))
            .expect("answer");
        let listed = answer["extensions"].as_array().expect("listed");
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        listed
            .iter()
            .map(|held| (text(&held["id"]), text(&held["name"])))
            .collect()
    }

    /// A real Chromium, with no port: only the pipe is used.
    #[test]
    fn extensions_are_loaded_and_taken_out_over_the_pipe_of_a_browser() {
        let search = std::env::var_os("PATH").unwrap_or_default();
        let Some(program) = ["chromium", "chromium-browser", "google-chrome"]
            .into_iter()
            .find_map(|name| orcxide_core::find_command(name, &search))
        else {
            return;
        };
        let root = scratch("extension-pipe");
        let folder = root.join("made");
        std::fs::create_dir_all(&folder).expect("directory");
        std::fs::write(
            folder.join("manifest.json"),
            r#"{"manifest_version": 3, "name": "Made up", "version": "1"}"#,
        )
        .expect("manifest");
        let profile = root.join("profile");
        let held = super::super::load_unpacked(&profile, &folder).expect("kept");
        let mut command = command(&program.display().to_string());
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            // CI's runners give a program no user namespace to make its sandbox of.
            .args([
                "--headless=new",
                "--no-sandbox",
                "--no-first-run",
                "about:blank",
            ])
            .stderr(Stdio::null());
        let mut browser = Loader::piped(&mut command).spawn().expect("browser");
        let mut loader = Loader::of(&mut browser, &profile).expect("pipe");
        // A headless Chromium that starts on a loaded machine can take longer than a user is made to wait for.
        // One that ends closes the pipe, which fails the wait at once.
        loader.patience = PATIENCE;
        loader.bring_up_to_date();
        // The id that is kept is the one the browser gives.
        let ours = (held.id.clone(), "Made up".to_owned());
        // The browser may answer the load before the extension is listed.
        let deadline = Instant::now() + PATIENCE;
        while loaded(&mut loader).is_empty() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(loaded(&mut loader), [ours]);
        assert_eq!(super::super::failures(&profile), BTreeMap::new());
        super::super::turn(&profile, &held.id, false).expect("off");
        loader.bring_up_to_date();
        assert_eq!(loaded(&mut loader), []);
        let _ = browser.kill();
        let _ = browser.wait();
    }
}
