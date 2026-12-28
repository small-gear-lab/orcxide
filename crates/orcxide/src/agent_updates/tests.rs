use std::os::unix::fs::symlink;

use super::*;

/// A directory of the test's own, gone with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        Self(root.canonicalize().expect("canonicalize"))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A computer of its own in `root`, whose releases are those of `releases`.
fn host(root: &Path, releases: &'static [(&'static str, &'static str)]) -> Host {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    Host {
        search: std::env::join_paths([bin, "/usr/bin".into(), "/bin".into()]).expect("path"),
        home: root.to_owned(),
        fetch: Arc::new(move |url| {
            let found = releases.iter().find(|(part, _)| url.contains(part));
            found
                .map(|(_, body)| (*body).to_owned())
                .ok_or_else(|| format!("{url} answered 404"))
        }),
    }
}

fn script(at: &Path, body: &str) {
    std::fs::create_dir_all(at.parent().expect("parent")).expect("directory");
    std::fs::write(at, format!("#!/bin/sh\n{body}")).expect("script");
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).expect("mode");
}

/// A stand-in for `claude`, whose `update` writes the version that it says afterwards.
fn claude(root: &Path, on_update: &str) {
    let body = format!(
        "here=$(dirname \"$0\")\ncase $1 in\n--version) cat \"$here/version\" 2>/dev/null || echo '1.0.0 (Claude Code)' ;;\nupdate) {on_update} ;;\nesac\n"
    );
    script(&root.join("bin/claude"), &body);
}

const NEWER: &[(&str, &str)] = &[("claude-code-releases/latest", "1.2.0\n")];

#[test]
fn a_version_is_read_from_what_a_tool_prints() {
    for (printed, version) in [
        ("1.0.0 (Claude Code)", Some("1.0.0")),
        ("codex-cli 0.130.0\n", Some("0.130.0")),
        ("v2.1.0-beta.1", Some("2.1.0-beta.1")),
        ("build 12.4 of 3.4.5", Some("3.4.5")),
        ("no version 1.2", None),
    ] {
        assert_eq!(version_of(printed).as_deref(), version, "{printed}");
    }
}

#[test]
fn the_mode_is_reminders_for_a_day_and_then_updates() {
    let mut kept = Kept::default();
    kept.start(1000);
    assert_eq!(mode("", kept.default_on(1000)), Mode::Remind);
    assert_eq!(mode("", kept.default_on(1000 + DAY)), Mode::Auto);
    assert_eq!(mode("remind", true), Mode::Remind);
    assert_eq!(mode("off", true), Mode::Off);
    assert_eq!(mode("auto", false), Mode::Auto);
    // A clock set back does not stretch the wait past a day.
    kept.start(10);
    assert_eq!(kept.auto_from, 10 + DAY);
}

#[test]
fn the_card_offers_a_release_once_and_not_more_than_daily() {
    let mut kept = Kept::default();
    let first = vec!["claude 1.2.0".to_owned()];
    assert!(kept.offers(&first, DAY * 10));
    kept.close(first.clone(), DAY * 10);
    assert!(!kept.offers(&first, DAY * 30));
    let next = vec!["claude 1.3.0".to_owned()];
    assert!(!kept.offers(&next, DAY * 10 + 60));
    assert!(kept.offers(&next, DAY * 11));
}

#[test]
fn a_tool_behind_its_release_is_updated_and_read_again() {
    let root = Scratch::new("update");
    let host = host(root.path(), NEWER);
    claude(root.path(), "echo '1.2.0 (Claude Code)' >\"$here/version\"");
    let Checked::Behind(found) = check("claude", &host) else {
        panic!("not behind");
    };
    assert_eq!(
        (found.installed.as_str(), found.latest.as_str()),
        ("1.0.0", "1.2.0")
    );
    assert_eq!(found.command, "claude update");
    assert!(found.runnable);
    assert_eq!(update("claude", &host), Ok(()));
    assert_eq!(check("claude", &host), Checked::Current);
    assert_eq!(check("codex", &host), Checked::Unknown);
}

#[test]
fn an_update_that_stays_behind_says_what_was_read() {
    let root = Scratch::new("stays");
    let host = host(root.path(), NEWER);
    claude(
        root.path(),
        "printf '\\033[31mspin\\rno network\\033[0m\\n'; exit 1",
    );
    let failure = update("claude", &host).expect_err("failed");
    assert_eq!(failure.command.as_deref(), Some("claude update"));
    assert!(
        failure.output.starts_with("no network"),
        "{}",
        failure.output
    );
    assert!(failure.output.contains("latest release is 1.2.0"));
}

#[test]
fn an_updater_that_asks_a_question_is_stopped() {
    let root = Scratch::new("asks");
    let host = host(root.path(), NEWER);
    claude(root.path(), "echo 'Install anyways?'; sleep 60");
    let started = Instant::now();
    let failure = update("claude", &host).expect_err("stopped");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(
        failure.output.contains("asked a question"),
        "{}",
        failure.output
    );
}

#[test]
fn an_install_of_a_manager_is_left_to_it() {
    let found = |real: &str| Found {
        agent: "codex",
        program: "/usr/local/bin/codex".into(),
        real: real.into(),
    };
    let said = |real: &str| {
        let update = update_of(&found(real), "0.130.0".into(), "0.131.0".into());
        (update.command, update.runnable)
    };
    assert_eq!(
        said("/home/linuxbrew/.linuxbrew/Caskroom/codex/0.130.0/codex"),
        ("brew upgrade --cask codex".to_owned(), false)
    );
    assert_eq!(
        said("/h/.local/share/mise/installs/codex/0.130.0/bin/codex"),
        ("mise upgrade codex".to_owned(), false)
    );
    assert_eq!(
        said("/h/.volta/tools/image/packages/@openai/codex/bin/codex.js"),
        ("volta install @openai/codex@latest".to_owned(), false)
    );
    // One that npm installed where this account can write.
    let root = Scratch::new("npm-old");
    let real = root
        .path()
        .join("lib/node_modules/@openai/codex/bin/codex.js");
    std::fs::create_dir_all(real.parent().expect("parent")).expect("directory");
    std::fs::write(&real, "").expect("write");
    let old = update_of(
        &found(real.to_str().expect("text")),
        "0.100.0".into(),
        "0.131.0".into(),
    );
    assert!(old.command.starts_with("npm install -g @openai/codex"));
    assert!(!old.runnable);
}

#[test]
fn an_install_that_cannot_be_written_says_where_it_is() {
    let root = Scratch::new("locked");
    let locked = root.path().join("locked");
    script(&locked.join("claude"), "");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).expect("mode");
    let found = Found {
        agent: "claude",
        program: locked.join("claude"),
        real: locked.join("claude"),
    };
    let update = update_of(&found, "1.0.0".into(), "1.2.0".into());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("mode");
    // Root writes anywhere.
    if !rustix::process::getuid().is_root() {
        assert!(!update.runnable);
        assert!(update.message.expect("message").contains("locked"));
    }
}

#[test]
fn only_the_native_install_of_claude_is_updated_by_itself() {
    let root = Scratch::new("auto");
    let mut host = host(root.path(), NEWER);
    let versions = root.path().join(".local/share/claude/versions");
    let local = root.path().join(".local/bin");
    std::fs::create_dir_all(&versions).expect("versions");
    std::fs::create_dir_all(&local).expect("bin");
    // A real program of this computer stands in for the binary.
    std::fs::copy("/bin/true", versions.join("1.0.0")).expect("copy");
    symlink(versions.join("1.0.0"), local.join("claude")).expect("link");
    host.search = local.into_os_string();
    let update = Update {
        agent: "claude",
        installed: "1.0.0".into(),
        latest: "1.2.0".into(),
        command: "claude update".into(),
        message: None,
        runnable: true,
    };
    let none = |_: &str| None;
    assert!(may_update_by_itself(&update, &host, false, &none));
    let off = |name: &str| (name == "DISABLE_AUTOUPDATER").then(|| "1".to_owned());
    assert!(!may_update_by_itself(&update, &host, false, &off));
    let settings = root.path().join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().expect("parent")).expect("directory");
    std::fs::write(&settings, r#"{"autoUpdates":false}"#).expect("write");
    assert!(!may_update_by_itself(&update, &host, false, &none));
    assert!(may_update_by_itself(&update, &host, true, &none));
    std::fs::write(&settings, r#"{"minimumVersion":"1.0.0"}"#).expect("write");
    assert!(!may_update_by_itself(&update, &host, true, &none));
    let other = Update {
        agent: "codex",
        ..update
    };
    assert!(!may_update_by_itself(&other, &host, true, &none));
}
