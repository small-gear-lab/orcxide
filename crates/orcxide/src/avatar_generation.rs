// Making a picture for a bot with an agent that can make images, ported from Orca (https://github.com/stablyai/orca),
// commit 544803b9c:
//   src/shared/avatar-generation/avatar-generation-prompt.ts
//   src/main/avatar-generation/avatar-image-agent-run.ts
//   src/main/avatar-generation/avatar-image-agent-output.ts
//   src/main/avatar-generation/avatar-image-file-read.ts
//   src/main/avatar-generation/avatar-generation-capability.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One short run of Codex, outside the user's chats, that makes a single picture.

use std::fs;
use std::io::{Read, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;

/// The most characters of a description, as Orca's field takes.
pub const MOST_CHARS: usize = 500;
/// Image tools take 30 to 60 s; a stuck run is stopped well before the user gives up on it.
const TIMEOUT: Duration = Duration::from_mins(4);
const MOST_OUTPUT: u64 = 2 * 1024 * 1024;
const MOST_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    SignedOut,
    UsageLimit,
    NoImage,
    TimedOut,
    Failed,
    Canceled,
}

/// Where Codex is and where it keeps what it makes.
#[derive(Debug, Clone)]
pub struct Codex {
    /// The program and the arguments before those of Codex; a test puts a script here.
    pub command: Vec<String>,
    pub home: PathBuf,
}

/// Whether Codex can be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Yes,
    SignedOut,
    /// Not installed, or without its image tool.
    No,
}

impl Codex {
    pub fn of_user() -> Self {
        let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
        let home = home.or_else(|| {
            let home = std::env::var_os("HOME")?;
            Some(PathBuf::from(home).join(".codex"))
        });
        Self {
            command: vec!["codex".to_owned()],
            home: home.unwrap_or_default(),
        }
    }

    fn started(&self) -> Command {
        let mut command = Command::new(self.command.first().map_or("codex", String::as_str));
        command.args(self.command.iter().skip(1));
        command.env("CODEX_HOME", &self.home);
        command
    }

    /// What a quick question to it answers, when it succeeds.
    fn answered(&self, arguments: &[&str]) -> Option<String> {
        let mut command = self.started();
        command.args(arguments);
        let child = spawned(&mut command, None).ok()?;
        let (code, out, _) =
            waited(child, Duration::from_secs(20), &AtomicBool::new(false)).ok()?;
        (code == Some(0)).then_some(out)
    }

    pub fn ready(&self) -> Ready {
        let features = self.answered(&["features", "list"]);
        if !features.is_some_and(|list| image_generation(&list)) {
            return Ready::No;
        }
        // Codex's own check covers keyring logins too, which keep no `auth.json`.
        if self.answered(&["login", "status"]).is_some() {
            Ready::Yes
        } else {
            Ready::SignedOut
        }
    }

    /// Make one picture of `description`: the bytes of its file.
    pub fn make(&self, description: &str, stop: &AtomicBool) -> Result<Vec<u8>, Failure> {
        static RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let run = RUNS.fetch_add(1, Ordering::Relaxed);
        let name = format!("orcxide-avatar-{}-{run}", std::process::id());
        let cwd = std::env::temp_dir().join(name);
        // Only a folder that this run made is removed after it.
        fs::create_dir(&cwd).map_err(|_| Failure::Failed)?;
        let made = self.run_in(&cwd, &prompt(description), stop);
        let _ = fs::remove_dir_all(&cwd);
        made
    }

    fn run_in(&self, cwd: &Path, prompt: &str, stop: &AtomicBool) -> Result<Vec<u8>, Failure> {
        let mut command = self.started();
        // Read-only: the image tool saves under `CODEX_HOME` by itself; the run needs no shell or writes. Low effort
        // makes the same picture about a fifth faster than a high default.
        command.args([
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--ephemeral",
            "-s",
            "read-only",
            "-c",
            "features.plugins=false",
            "-c",
            "model_reasoning_effort=\"low\"",
            "-C",
        ]);
        command.arg(cwd).arg("-").current_dir(cwd);
        let child = spawned(&mut command, Some(prompt)).map_err(|_| Failure::Failed)?;
        let (code, out, errors) = waited(child, TIMEOUT, stop)?;
        // The run is one-off: its pictures must not pile up.
        let made = thread_id(&out).map(|id| self.home.join("generated_images").join(id));
        let picture = made.as_deref().and_then(newest_picture);
        if let Some(made) = made
            && fs::symlink_metadata(&made).is_ok_and(|made| made.is_dir())
        {
            let _ = fs::remove_dir_all(made);
        }
        if let Some(picture) = picture {
            return Ok(picture);
        }
        let failure = failure(&out, &errors);
        if code == Some(0) && failure == Failure::Failed {
            return Err(Failure::NoImage);
        }
        Err(failure)
    }
}

/// One line, with the user's text as the subject inside fixed instructions.
fn prompt(description: &str) -> String {
    let subject: Vec<&str> = description.split_whitespace().collect();
    let subject: String = subject.join(" ").chars().take(MOST_CHARS).collect();
    [
        "Use your image generation tool to create exactly one image, then stop.",
        "It is a profile avatar for an AI assistant in a chat app, shown small and cropped to a circle, so it must read \
         instantly at thumbnail size.",
        &format!("Subject: {subject}"),
        "Make it a square 1:1 image with the subject centered and filling most of the frame, on a simple uncluttered \
         background that runs to the edges.",
        "Use a stylized character illustration with bold readable shapes and a limited palette, unless the subject \
         names another art style.",
        "Do not draw a circle, badge, border or frame. No text, letters, logos, watermarks or interface elements.",
        "Do not run shell commands or edit files.",
    ]
    .join(" ")
}

/// `codex features list` prints one `name  stage  enabled` row for each feature.
fn image_generation(list: &str) -> bool {
    list.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("image_generation") && words.next_back() == Some("true")
    })
}

fn spawned(command: &mut Command, input: Option<&str>) -> std::io::Result<Child> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // With what it starts, so that stopping it stops them.
        .process_group(0)
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take()
        && let Some(input) = input
    {
        // One that does not read it says why by how it ends.
        let _ = stdin.write_all(input.as_bytes());
    }
    Ok(child)
}

fn drained(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = (&mut pipe).take(MOST_OUTPUT).read_to_end(&mut kept);
            // What is beyond is read too, so that the writer is not held.
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        }
        String::from_utf8_lossy(&kept).into_owned()
    })
}

/// The exit code and both outputs of `child`, which is killed when `stop` is set or `timeout` has passed.
fn waited(
    mut child: Child,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<(Option<i32>, String, String), Failure> {
    let out = drained(child.stdout.take());
    let errors = drained(child.stderr.take());
    let until = Instant::now() + timeout;
    let ended = loop {
        if stop.load(Ordering::Relaxed) {
            break Err(Failure::Canceled);
        }
        if Instant::now() > until {
            break Err(Failure::TimedOut);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break Err(Failure::Failed),
        }
    };
    // Also after it ended: what it left running holds the outputs open.
    let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
    let _ = child.wait();
    let code = ended?;
    Ok((
        code,
        out.join().unwrap_or_default(),
        errors.join().unwrap_or_default(),
    ))
}

fn records(out: &str) -> impl Iterator<Item = Value> {
    out.lines()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
}

/// `codex exec --json` names its thread first; the image tool saves under that thread's id.
fn thread_id(out: &str) -> Option<String> {
    let started = records(out).find(|record| record["type"] == "thread.started")?;
    let id = started["thread_id"].as_str()?;
    // The id becomes a part of a path.
    let safe = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    safe.then(|| id.to_owned())
}

/// The newest picture that lies in `directory` itself: no link is followed.
fn newest_picture(directory: &Path) -> Option<Vec<u8>> {
    if !fs::symlink_metadata(directory).ok()?.is_dir() {
        return None;
    }
    let pictures = fs::read_dir(directory).ok()?.flatten().filter_map(|entry| {
        let path = entry.path();
        let kind = path.extension()?.to_str()?.to_ascii_lowercase();
        let data = fs::symlink_metadata(&path).ok()?;
        let fits = data.is_file() && data.len() > 0 && data.len() <= MOST_BYTES;
        (matches!(kind.as_str(), "png" | "jpg" | "jpeg") && fits)
            .then_some((data.modified().ok()?, path))
    });
    fs::read(pictures.max()?.1).ok()
}

/// Why a finished run saved no picture: from its error events and its error output only, as usage events carry bare
/// numbers like 401 or 429 tokens.
fn failure(out: &str, errors: &str) -> Failure {
    let said = records(out)
        .filter(|record| record["type"] == "error" || record["type"] == "turn.failed")
        .fold(errors.to_owned(), |mut said, record| {
            for key in ["message", "error"] {
                let value = &record[key];
                let text = value.as_str().or_else(|| value["message"].as_str());
                said.push('\n');
                said.push_str(text.unwrap_or_default());
            }
            said
        });
    let said = said.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| said.contains(word));
    if has(&[
        "usage limit",
        "rate limit",
        "quota",
        "too many requests",
        "429",
        "out of credits",
        "credits exhausted",
    ]) {
        Failure::UsageLimit
    } else if has(&[
        "not logged in",
        "not signed in",
        "log in again",
        "sign in again",
        "please log in",
        "please sign in",
        "unauthorized",
        "401",
        "authentication failed",
        "authentication required",
        "invalid api key",
        "token expired",
        "token revoked",
    ]) {
        Failure::SignedOut
    } else {
        Failure::Failed
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A stand-in for Codex in `root`, and its home. What it does is said by the description it is given.
    pub fn codex(root: &Path) -> Codex {
        let home = root.join("codex-home");
        fs::create_dir_all(&home).expect("directory");
        let script = root.join("codex.sh");
        fs::write(
            &script,
            r#"case "$1 $2" in
"features list") echo "image_generation  stable  true";;
"login status") ;;
*) asked=$(cat)
   case "$asked" in
   *"Subject: limit "*) echo '{"type":"error","message":"You hit your usage limit"}'; exit 1;;
   *"Subject: slow "*) sleep 30;;
   *"Subject: words "*) echo '{"type":"thread.started","thread_id":"t0"}';;
   *) made="$CODEX_HOME/generated_images/t-1"
      mkdir -p "$made"
      cp "$CODEX_HOME/made.png" "$made/one.png"
      echo '{"type":"thread.started","thread_id":"t-1"}';;
   esac;;
esac
"#,
        )
        .expect("written");
        let script = script.to_string_lossy().into_owned();
        Codex {
            command: vec!["/bin/sh".to_owned(), script],
            home,
        }
    }

    #[test]
    fn a_picture_is_taken_from_where_the_run_saved_it_and_nothing_stays() {
        let root = std::env::temp_dir().join(format!("orcxide-generate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let codex = codex(&root);
        fs::write(codex.home.join("made.png"), "a picture").expect("written");
        assert_eq!(codex.ready(), Ready::Yes);
        let go = AtomicBool::new(false);
        assert_eq!(codex.make("an owl", &go).as_deref(), Ok(&b"a picture"[..]));
        assert!(!codex.home.join("generated_images").join("t-1").exists());
        assert_eq!(codex.make("limit", &go), Err(Failure::UsageLimit));
        assert_eq!(codex.make("words", &go), Err(Failure::NoImage));
        let stop = AtomicBool::new(true);
        assert_eq!(codex.make("slow", &stop), Err(Failure::Canceled));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_description_is_one_line_inside_the_instructions() {
        let asked = prompt("  a\nred   owl ");
        assert!(asked.contains("Subject: a red owl Make it"), "{asked}");
        assert!(image_generation("image_generation  stable  true\n"));
        assert!(!image_generation("image_generation  stable  false\n"));
        assert_eq!(
            thread_id(r#"{"type":"thread.started","thread_id":"../x"}"#),
            None
        );
    }
}
