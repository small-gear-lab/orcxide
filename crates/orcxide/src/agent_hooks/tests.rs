//! Every change is made in a home of the test's own.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::*;

struct Home(Places);

impl Home {
    fn new(name: &str) -> Self {
        let home =
            std::env::temp_dir().join(format!("orcxide-hooks-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).expect("home");
        Self(Places {
            config: home.join(".config"),
            home,
            variables: BTreeMap::new(),
        })
    }

    fn write(&self, file: &str, text: &str) -> PathBuf {
        let path = self.0.home.join(file);
        fs::create_dir_all(path.parent().expect("directory")).expect("directory");
        fs::write(&path, text).expect("write");
        path
    }

    /// Every file, with what it holds.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        fn walk(directory: &Path, found: &mut BTreeMap<PathBuf, String>) {
            for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    walk(&entry.path(), found);
                } else {
                    let text = fs::read_to_string(entry.path()).unwrap_or_default();
                    found.insert(entry.path(), text);
                }
            }
        }
        let mut found = BTreeMap::new();
        walk(&self.0.home, &mut found);
        found
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0.home);
    }
}

fn value(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("read")).expect("JSON")
}

#[test]
fn the_settings_of_the_user_are_kept_and_come_back_as_they_were() {
    let home = Home::new("keep");
    let mine = json!({
        "zeta": 1,
        "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "mine"}]}]},
        "alpha": 2,
    });
    let text = format!("{mine:#}\n");
    let file = home.write(".claude/settings.json", &text);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).expect("mode");
    apply(&home.0, "claude", true).expect("installed");
    let written = value(&file);
    let keys: Vec<&String> = written.as_object().expect("object").keys().collect();
    assert_eq!(keys, ["zeta", "hooks", "alpha"]);
    assert_eq!(written["hooks"]["Stop"][0], mine["hooks"]["Stop"][0]);
    assert_eq!(
        written["hooks"]["Stop"][1]["hooks"][0]["command"],
        home.0.command("claude", "Stop")
    );
    let mode = fs::metadata(&file).expect("there").permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert_eq!(
        fs::read_to_string(home.0.home.join(".claude/settings.json.bak")).expect("copy"),
        text
    );
    // A second time changes nothing, not even the copy.
    apply(&home.0, "claude", true).expect("installed");
    assert_eq!(
        fs::read_to_string(home.0.home.join(".claude/settings.json.bak")).expect("copy"),
        text
    );
    apply(&home.0, "claude", false).expect("removed");
    assert_eq!(fs::read_to_string(&file).expect("read"), text);
}

#[test]
fn a_file_that_is_not_understood_is_left_alone() {
    let home = Home::new("odd");
    for text in [
        "{ // a comment\n}",
        "[1]",
        "{\"hooks\": []}",
        "{\"hooks\": {\"Stop\": 1}}",
    ] {
        let file = home.write(".claude/settings.json", text);
        assert!(apply(&home.0, "claude", true).is_err(), "{text}");
        assert_eq!(fs::read_to_string(&file).expect("read"), text);
    }
}

#[test]
fn a_linked_file_stays_a_link_and_a_broken_link_is_not_written() {
    let home = Home::new("link");
    let kept = home.write("dotfiles/gemini.json", "{}");
    fs::create_dir_all(home.0.home.join(".gemini")).expect("directory");
    let link = home.0.home.join(".gemini/settings.json");
    symlink(&kept, &link).expect("link");
    apply(&home.0, "gemini", true).expect("installed");
    assert!(fs::symlink_metadata(&link).expect("there").is_symlink());
    assert!(value(&kept)["hooks"]["BeforeAgent"].is_array());
    fs::remove_file(&kept).expect("remove");
    fs::remove_file(home.0.home.join("dotfiles/gemini.json.bak")).ok();
    assert!(apply(&home.0, "gemini", true).is_err());
    assert!(!kept.exists());
}

#[test]
fn every_agent_is_installed_and_removed_again_in_a_home_of_its_own() {
    let home = Home::new("all");
    home.write(".factory/hooks.json", "{\n  \"Stop\": []\n}\n");
    home.write(".kiro/agents/mine.json", "{\n  \"name\": \"mine\"\n}\n");
    for name in ["dsh-hooks-claude-code", "dsh-hook-protocol"] {
        let package = format!(".dsh/profiles/p/node_modules/@deepseek-ai/{name}/package.json");
        home.write(&package, "{}");
    }
    let before = home.files();
    for agent in AGENTS_WITH_FILES {
        apply(&home.0, agent, true).expect(agent);
    }
    let after = home.files();
    assert!(after.len() > before.len() + 20, "{}", after.len());
    for agent in AGENTS_WITH_FILES {
        apply(&home.0, agent, true).expect(agent);
    }
    assert_eq!(home.files(), after, "a second time changes nothing");
    for agent in AGENTS_WITH_FILES {
        apply(&home.0, agent, false).expect(agent);
    }
    for (path, text) in home.files() {
        let is_copy = path.extension().is_some_and(|e| e == "bak");
        assert!(
            is_copy || !text.contains("orcxide-hook.sh"),
            "{}: {text}",
            path.display()
        );
        assert!(is_copy || !text.contains(MARKER), "{}", path.display());
    }
}

#[test]
fn the_files_of_the_user_with_the_names_of_ours_are_not_touched() {
    let home = Home::new("theirs");
    let file = home.write(".config/amp/plugins/orcxide-agent-status.ts", "mine\n");
    for on in [true, false] {
        assert!(apply(&home.0, "amp", on).is_err());
        assert_eq!(fs::read_to_string(&file).expect("read"), "mine\n");
    }
    let managed = "{\"managed_hooks_path\": \"/theirs\"}";
    let file = home.write(".config/muse/settings.json", managed);
    for on in [true, false] {
        apply(&home.0, "muse", on).expect("left");
        assert_eq!(fs::read_to_string(&file).expect("read"), managed);
    }
}

#[test]
fn dsh_is_left_alone_while_a_profile_lacks_what_the_hooks_need() {
    let home = Home::new("dsh");
    fs::create_dir_all(home.0.home.join(".dsh/profiles/p")).expect("profile");
    apply(&home.0, "dsh", true).expect("nothing");
    assert!(!home.0.home.join(".dsh/cordis.patch.yml").exists());
}

#[test]
fn the_script_reports_only_from_a_terminal_of_orcxide_and_answers_who_waits() {
    let home = Home::new("script");
    let script = home.write("hook.sh", SCRIPT_TEXT);
    let program = home.0.home.join("cli");
    crate::stand_in::write(&program, "#!/bin/sh\necho \"$*\" > \"$0.said\"\nexit 2\n");
    let run = |agent: &str, event: &str, variables: &[(&str, &Path)]| {
        let mut child = Command::new("/bin/sh")
            .arg(&script)
            .args([agent, event])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .envs(variables.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("sh");
        let _ = child.stdin.take().expect("input").write_all(b"{}");
        let done = child.wait_with_output().expect("done");
        assert!(done.status.success(), "a hook never fails");
        String::from_utf8_lossy(&done.stdout).into_owned()
    };
    let said = home.0.home.join("cli.said");
    assert_eq!(run("claude", "Stop", &[]), "");
    assert_eq!(run("gemini", "AfterAgent", &[]), "{}\n");
    assert!(!said.exists());
    let inside = [
        ("ORCXIDE_STATUS", script.as_path()),
        ("ORCXIDE_CLI", &program),
    ];
    assert_eq!(run("antigravity", "PreToolUse", &inside), "");
    assert_eq!(
        fs::read_to_string(&said).expect("run"),
        "hook from antigravity PreToolUse\n"
    );
    fs::remove_file(&said).expect("remove");
    let given = [inside[0], inside[1], (GIVEN_VARIABLE, script.as_path())];
    run("claude", "Stop", &given);
    assert!(!said.exists());
}

#[test]
fn the_command_runs_the_script_and_does_nothing_when_it_is_gone() {
    let home = Home::new("command");
    let run = |command: &str| {
        let done = Command::new("sh")
            .args(["-c", command])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .output()
            .expect("sh");
        assert!(done.status.success());
        String::from_utf8_lossy(&done.stdout).into_owned()
    };
    let command = home.0.command("gemini", "BeforeAgent");
    assert!(json::is_ours(&command));
    assert_eq!(run(&command), "{}\n");
    assert_eq!(
        install(&home.0, OsStr::new(""), true, &[]),
        Vec::<String>::new()
    );
    assert_eq!(run(&command), "{}\n");
}

#[test]
fn only_the_files_of_installed_agents_are_made() {
    let home = Home::new("installed");
    let bin = home.0.home.join("bin");
    let program = home.write("bin/gemini", "");
    crate::stand_in::write(&program, "#!/bin/sh\n");
    assert_eq!(
        install(&home.0, bin.as_os_str(), true, &[]),
        Vec::<String>::new()
    );
    assert!(home.0.home.join(".gemini/settings.json").exists());
    assert!(!home.0.home.join(".claude").exists());
    // One that is disabled has its hooks taken out, though they are on for the others.
    assert_eq!(
        install(&home.0, bin.as_os_str(), true, &["gemini".to_owned()]),
        Vec::<String>::new()
    );
    assert_eq!(value(&home.0.home.join(".gemini/settings.json")), json!({}));
    assert_eq!(
        install(&home.0, bin.as_os_str(), false, &[]),
        Vec::<String>::new()
    );
    assert_eq!(value(&home.0.home.join(".gemini/settings.json")), json!({}));
}

#[test]
fn a_start_is_given_what_the_window_had_not_put_in_for_it() {
    let home = std::env::temp_dir().join(format!("orcxide-give-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).expect("home");
    let places = Places {
        home: home.clone(),
        config: home.join(".config"),
        variables: std::collections::BTreeMap::new(),
    };
    let mut launch = Launch {
        id: Some("mimo-code"),
        directory: None,
        key: None,
        name: "MiMo".to_owned(),
        program: home.join("mimo"),
        arguments: Vec::new(),
        head: 0,
        environment: Vec::new(),
        mcp_servers: Vec::new(),
        prompt: None,
        host: None,
        custom: None,
    };
    give_to(&places, &mut launch).expect("given");
    let [(variable, directory)] = launch.environment.as_slice() else {
        panic!("{:?}", launch.environment);
    };
    assert_eq!(variable, "MIMOCODE_CONFIG_DIR");
    assert!(
        Path::new(directory)
            .join("plugins/orcxide-status.js")
            .is_file()
    );

    launch.id = Some("gemini");
    give_to(&places, &mut launch).expect("given");
    assert!(home.join(".gemini/settings.json").is_file());
    assert!(places.script().is_file());
    let _ = fs::remove_dir_all(home);
}

#[test]
fn a_pi_like_agent_of_the_user_gets_the_extension_and_pi_keeps_its_own() {
    let home = Home::new("custom-pi");
    let folders = [Some("~/.gentle-shell".to_owned()), None];
    assert_eq!(custom_pi(&home.0, &folders, true), Vec::<String>::new());
    let own = home
        .0
        .home
        .join(".gentle-shell/extensions/orcxide-agent-status.ts");
    let usual = home
        .0
        .home
        .join(".pi/agent/extensions/orcxide-agent-status.ts");
    let text = fs::read_to_string(&own).expect("written");
    assert!(text.contains("\"hook\", \"from\", \"pi\""), "{text}");
    assert!(usual.is_file());
    assert_eq!(custom_pi(&home.0, &folders, false), Vec::<String>::new());
    assert!(!own.exists());
    assert!(usual.is_file());
}

#[test]
fn the_files_of_an_agent_say_whether_its_hooks_are_in_them() {
    let home = Home::new("present");
    // DSH takes hooks only where its profiles have what they need.
    for package in ["dsh-hooks-claude-code", "dsh-hook-protocol"] {
        let package =
            format!(".dsh/profiles/usual/node_modules/@deepseek-ai/{package}/package.json");
        home.write(&package, "{}");
    }
    for agent in AGENTS_WITH_FILES {
        assert_eq!(present(&home.0, agent), Some(false), "{agent} before");
        apply(&home.0, agent, true).expect(agent);
        assert_eq!(present(&home.0, agent), Some(true), "{agent} on");
        apply(&home.0, agent, false).expect(agent);
        assert_eq!(present(&home.0, agent), Some(false), "{agent} off");
    }
    assert_eq!(present(&home.0, "opencode"), None);
}
