use std::fs;
use std::io::Write as _;
use std::process::{Command, Stdio};

use super::*;

/// A host that is a directory of this machine, reached with a stand-in of `ssh`. Nothing of the variables of the one
/// who runs the test is passed to it, so that no file outside of the directory is named.
struct Host {
    root: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Host {
    fn new(name: &str, programs: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-hh-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let bin = root.join("bin");
        fs::create_dir_all(&bin).expect("directory");
        fs::create_dir_all(root.join("home")).expect("directory");
        for program in programs {
            crate::stand_in::write(bin.join(program), "#!/bin/sh\necho 1.0.0\n");
        }
        // A login shell that does not read the profile of this machine.
        crate::stand_in::write(root.join("shell"), "#!/bin/sh\nshift\nexec sh -c \"$1\"\n");
        let ssh = format!(
            "#!/bin/sh\nfor last; do :; done\ncd '{0}/home' || exit 1\n\
             exec env -i HOME='{0}/home' SHELL='{0}/shell' PATH='{0}/bin:/usr/bin:/bin' TMPDIR='{0}' sh -c \"$last\"\n",
            root.display()
        );
        crate::stand_in::write(root.join("ssh"), &ssh);
        Self { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn install(&self, on: bool) -> Vec<String> {
        let installed = self.installed(on);
        installed.failed
    }

    fn installed(&self, on: bool) -> Installed {
        let reach = Reach {
            destination: "there".to_owned(),
            ..Reach::default()
        };
        let staging = self.root.join("staging");
        let installed =
            install(&reach, &self.root.join("ssh"), &staging, on, &[]).expect("installed");
        assert!(!staging.exists());
        installed
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.home().join(file)).unwrap_or_default()
    }

    /// Run `command` as a terminal of this host runs it, and give what was written to the terminal.
    fn run(&self, command: &str, agent: Option<&str>, input: &str) -> String {
        let terminal = self.root.join("terminal");
        fs::write(&terminal, "").expect("terminal");
        let mut child = Command::new("sh")
            .args(["-c", &reporting(command, agent)])
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &self.root)
            .env("SSH_TTY", &terminal)
            .stdin(Stdio::piped())
            .spawn()
            .expect("sh");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("given");
        drop(stdin);
        assert!(child.wait().expect("waited").success());
        fs::read_to_string(terminal).expect("terminal")
    }
}

fn said(written: &str) -> Heard {
    let title = written
        .strip_prefix("\x1b]0;")
        .and_then(|rest| rest.strip_suffix('\x07'))
        .unwrap_or_else(|| panic!("no title: {written:?}"));
    heard(title.strip_prefix(TITLE).expect("ours")).expect("an event")
}

#[test]
fn a_hook_of_a_host_says_its_event_and_what_it_was_given_to_the_terminal() {
    let host = Host::new("said", &[]);
    let given = r#"{"session_id":"s1","prompt":"two\nlines; 日本語"}"#;
    let command = r#""$ORCXIDE_CLI" hook from claude UserPromptSubmit"#;
    let heard = said(&host.run(command, None, given));
    assert_eq!(
        (heard.agent, heard.event.as_str()),
        ("claude", "UserPromptSubmit")
    );
    assert_eq!(heard.payload["prompt"], "two\nlines; 日本語");
    // The agent that a terminal was started for is the only one that is heard in it.
    assert_eq!(host.run(command, Some("codex"), given), "");
    // What is too long for a title keeps what names the conversation.
    let long = format!(
        r#"{{"session_id":"s2","transcript_path":"/h/s2.jsonl","tool_name":"Bash","tool_response":"{}"}}"#,
        "x".repeat(60_000)
    );
    let heard = said(&host.run(command, Some("claude"), &long));
    assert_eq!(
        heard.payload,
        serde_json::json!({ "session_id": "s2", "transcript_path": "/h/s2.jsonl", "tool_name": "Bash" })
    );
    // Claude Code is told its hooks for the run, so the installed ones are silent.
    let asked = r#"printf '%s' "$ORCXIDE_HOOKS_GIVEN,$ORCXIDE_STATUS" > "$SSH_TTY""#;
    assert_eq!(host.run(asked, Some("claude"), ""), "1,host");
    assert_eq!(host.run(asked, Some("codex"), ""), ",host");
}

#[test]
fn only_an_event_of_a_known_agent_is_heard() {
    for said in [
        "claude:Stop",
        "nobody:Stop:e30=",
        "claude:Sto p:e30=",
        "claude::e30=",
        "claude:Stop:not base64",
    ] {
        assert_eq!(heard(said), None, "{said}");
    }
    assert!(heard("claude:Stop:e30=").is_some());
}

#[test]
fn the_hooks_given_for_a_run_call_the_command_of_the_host() {
    let claude = arguments("claude");
    assert_eq!(claude[0], "--settings");
    assert!(
        claude[1].contains("hook from claude PermissionRequest"),
        "{}",
        claude[1]
    );
    assert!(
        arguments("codex")
            .iter()
            .any(|a| a.contains("hook from codex Stop"))
    );
    assert_eq!(arguments("aider"), [] as [String; 0]);
}

#[test]
fn the_agents_of_a_host_are_given_their_hooks_and_lose_them_again() {
    let host = Host::new("install", &["claude", "codex", "opencode"]);
    let home = host.home();
    let settings = home.join(".claude/settings.json");
    fs::create_dir_all(home.join(".claude")).expect("directory");
    fs::create_dir_all(home.join("dotfiles")).expect("directory");
    fs::write(home.join("dotfiles/claude.json"), "{\"model\":\"opus\"}\n").expect("settings");
    std::os::unix::fs::symlink("../dotfiles/claude.json", &settings).expect("link");

    assert_eq!(host.install(true), [] as [String; 0]);
    let claude = host.read(".claude/settings.json");
    let script = format!(
        "{}/.config/orcxide/agent-hooks/orcxide-hook.sh",
        home.display()
    );
    assert!(claude.contains(&script), "{claude}");
    assert!(!claude.contains("staging"), "{claude}");
    assert!(claude.contains("\"model\""), "{claude}");
    assert!(fs::symlink_metadata(&settings).expect("there").is_symlink());
    assert_eq!(
        host.read("dotfiles/claude.json.bak"),
        "{\"model\":\"opus\"}\n"
    );
    // Codex runs them without being asked: the trust is of the files as they are on the host.
    assert!(crate::agent_trust::codex_hooks_trusted(
        &home.join(".codex")
    ));
    assert!(
        host.read(".orcxide-remote/agents/opencode/plugins/orcxide-status.js")
            .contains("opencode")
    );
    // An agent that is not there is left alone.
    assert!(!home.join(".gemini").exists());

    // The installed command reaches the terminal through the command of the host.
    let installed: serde_json::Value = serde_json::from_str(&claude).expect("json");
    let command = installed["hooks"]["Stop"][0]["hooks"][0]["command"]
        .as_str()
        .expect("a command");
    let heard = said(&host.run(command, None, "{\"session_id\":\"s\"}"));
    assert_eq!((heard.agent, heard.event.as_str()), ("claude", "Stop"));

    // Nothing is written again.
    fs::remove_file(home.join("dotfiles/claude.json.bak")).expect("removed");
    assert_eq!(host.install(true), [] as [String; 0]);
    assert!(!home.join("dotfiles/claude.json.bak").exists());
    assert_eq!(host.read(".claude/settings.json"), claude);

    assert_eq!(host.install(false), [] as [String; 0]);
    let claude = host.read(".claude/settings.json");
    assert!(!claude.contains("orcxide"), "{claude}");
    assert!(claude.contains("\"model\""), "{claude}");
    assert!(
        !home
            .join(".orcxide-remote/agents/opencode/plugins/orcxide-status.js")
            .exists()
    );
}

#[test]
fn a_file_that_changed_since_it_was_read_is_left() {
    let host = Host::new("changed", &[]);
    let file = host.home().join("f");
    fs::write(&file, "theirs").expect("file");
    let put = |old: &str, new: &str| {
        let mut child = Command::new("sh")
            .args(["-c", PUT, "sh"])
            .arg(&file)
            .args([old.len().to_string(), new.len().to_string()])
            .stdin(Stdio::piped())
            .spawn()
            .expect("sh");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin
            .write_all(format!("{old}{new}").as_bytes())
            .expect("given");
        drop(stdin);
        child.wait().expect("waited").success()
    };
    assert!(!put("other", "ours"));
    assert_eq!(fs::read_to_string(&file).expect("there"), "theirs");
    assert!(put("theirs", "ours"));
    assert_eq!(fs::read_to_string(&file).expect("there"), "ours");
}

#[test]
fn what_is_copied_from_a_host_is_all_that_is_changed() {
    let root = std::env::temp_dir().join(format!("orcxide-hh-read-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let places = Places {
        home: root.clone(),
        config: root.join(".config"),
        variables: BTreeMap::new(),
    };
    // What some agents need to be there before anything is changed.
    fs::create_dir_all(root.join(".factory")).expect("directory");
    fs::write(root.join(".factory/hooks.json"), "{\"Stop\":[]}").expect("file");
    fs::create_dir_all(root.join(".zcode/cli")).expect("directory");
    fs::write(root.join(".zcode/cli/setting.json"), "{}").expect("file");
    fs::create_dir_all(root.join(".kiro/agents")).expect("directory");
    fs::write(root.join(".kiro/agents/a.json"), "{}").expect("file");
    for package in ["dsh-hooks-claude-code", "dsh-hook-protocol"] {
        let package = root
            .join(".dsh/profiles/p/node_modules/@deepseek-ai")
            .join(package);
        fs::create_dir_all(package).expect("directory");
    }
    agent_hooks::write_script(&places).expect("script");
    let mut read = Vec::new();
    for agent in AGENTS_WITH_FILES {
        agent_hooks::apply(&places, agent, true).expect(agent);
        read.extend(agent_hooks::read_by(&places, agent));
    }
    let mut written = Vec::new();
    files_in(&root, &mut written).expect("files");
    assert!(written.len() > 25, "{written:?}");
    for file in written {
        let found = read.iter().any(|pattern| {
            pattern.components().count() == file.components().count()
                && pattern.components().zip(file.components()).all(|(p, f)| {
                    let p = p.as_os_str().to_string_lossy();
                    let f = f.as_os_str().to_string_lossy();
                    p == f || p.strip_prefix('*').is_some_and(|end| f.ends_with(end))
                })
        });
        assert!(found, "{} is not copied", file.display());
    }
    fs::remove_dir_all(&root).expect("removed");
}

#[test]
fn an_agent_that_a_host_does_not_have_is_named_for_a_later_pass() {
    let host = Host::new("missing", &["claude"]);
    let missing = host.installed(true).missing;
    assert!(missing.contains("codex") && !missing.contains("claude"));
}
