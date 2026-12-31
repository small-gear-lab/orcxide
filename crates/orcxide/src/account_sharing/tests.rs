use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Sharing, SystemHomes};
use crate::config::Account;

struct World {
    root: PathBuf,
    sharing: Sharing,
}

impl World {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("orcxide-share-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sharing = Sharing {
            accounts: root.join("accounts"),
            system: SystemHomes {
                claude: root.join("home/.claude"),
                claude_state: root.join("home/.claude.json"),
                usual_claude: true,
                codex: root.join("home/.codex"),
                sqlite_set: false,
            },
        };
        fs::create_dir_all(&sharing.system.claude).expect("directory");
        fs::create_dir_all(&sharing.system.codex).expect("directory");
        Self { root, sharing }
    }

    fn account(&self, agent: &str) -> Account {
        let directory = self.root.join("accounts").join(agent).join("work");
        fs::create_dir_all(&directory).expect("directory");
        Account {
            agent: agent.to_owned(),
            name: "work".to_owned(),
            directory,
        }
    }

    fn system(&self, path: &str) -> PathBuf {
        self.root.join("home").join(path)
    }

    fn prepare(&self, account: &Account) {
        assert_eq!(self.sharing.prepare(account, true), Vec::<String>::new());
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn put(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().expect("parent")).expect("directory");
    fs::write(file, text).expect("write");
}

fn read(file: &Path) -> String {
    fs::read_to_string(file).expect("read")
}

fn parsed(file: &Path) -> Value {
    serde_json::from_str(&read(file)).expect("JSON")
}

#[test]
fn a_claude_account_shares_history_and_takes_the_settings_that_are_not_its_own() {
    let world = World::new("claude");
    put(&world.system(".claude/projects/-a/1.jsonl"), "one\n");
    put(&world.system(".claude/history.jsonl"), "typed\n");
    put(&world.system(".claude/CLAUDE.md"), "memory\n");
    put(&world.system(".claude/commands/go.md"), "go\n");
    put(&world.system(".claude/skills/mine/SKILL.md"), "skill\n");
    put(&world.system(".claude/.credentials.json"), "secret\n");
    put(&world.system(".claude/sessions/1.json"), "{}");
    put(
        &world.system(".claude/settings.json"),
        &json!({"model": "opus", "apiKeyHelper": "key", "theme": "dark",
            "env": {"EDITOR": "vi", "ANTHROPIC_API_KEY": "secret"}})
        .to_string(),
    );
    put(
        &world.system(".claude.json"),
        &json!({"theme": "dark", "oauthAccount": {"emailAddress": "me@example.org"},
            "mcpServers": {"a": {"command": "serve", "env": {"AWS_SECRET_ACCESS_KEY": "s", "X": "1"}}},
            "projects": {"/p": {"hasTrustDialogAccepted": true, "history": [1]}}})
        .to_string(),
    );
    let account = world.account("claude");
    let own = |path: &str| account.directory.join(path);
    world.prepare(&account);

    assert_eq!(read(&own("projects/-a/1.jsonl")), "one\n");
    assert!(own("projects").is_symlink() && own("history.jsonl").is_symlink());
    assert!(world.sharing.shares_history(&account));
    assert!(!world.sharing.keeps_own_history(&account));
    assert_eq!(read(&own("CLAUDE.md")), "@~/.claude/CLAUDE.md\n");
    assert_eq!(read(&own("commands/go.md")), "go\n");
    assert_eq!(read(&own("skills/mine/SKILL.md")), "skill\n");
    assert!(!own(".credentials.json").exists() && !own("sessions").exists());
    assert_eq!(
        parsed(&own("settings.json")),
        json!({"model": "opus", "theme": "dark", "env": {"EDITOR": "vi"}})
    );
    let state = parsed(&own(".claude.json"));
    assert_eq!(
        state,
        json!({"theme": "dark",
            "mcpServers": {"a": {"command": "serve", "env": {"X": "1"}}},
            "projects": {"/p": {"hasTrustDialogAccepted": true}}})
    );

    // What the account saved stays until the user changes the same entry; its own entries always stay.
    put(
        &own("settings.json"),
        &json!({"model": "haiku", "theme": "dark", "env": {"EDITOR": "vi", "ANTHROPIC_API_KEY": "its"}})
            .to_string(),
    );
    world.prepare(&account);
    assert_eq!(parsed(&own("settings.json"))["model"], "haiku");
    put(
        &world.system(".claude/settings.json"),
        &json!({"model": "sonnet", "env": {}}).to_string(),
    );
    world.prepare(&account);
    assert_eq!(
        parsed(&own("settings.json")),
        json!({"model": "sonnet", "env": {"ANTHROPIC_API_KEY": "its"}})
    );
}

#[test]
fn an_account_keeps_what_it_holds() {
    let world = World::new("own");
    put(&world.system(".claude/projects/-a/1.jsonl"), "usual\n");
    put(&world.system(".claude/history.jsonl"), "usual\n");
    put(&world.system(".claude/CLAUDE.md"), "memory\n");
    put(
        &world.system(".claude/settings.json"),
        &json!({"model": "opus", "theme": "dark"}).to_string(),
    );
    let account = world.account("claude");
    let own = |path: &str| account.directory.join(path);
    put(&own("projects/-a/1.jsonl"), "its own\n");
    put(&own("history.jsonl"), "its own\n");
    put(&own("CLAUDE.md"), "its memory\n");
    put(
        &own("settings.json"),
        &json!({"model": "haiku"}).to_string(),
    );
    world.prepare(&account);

    assert!(!own("projects").is_symlink());
    assert_eq!(read(&own("projects/-a/1.jsonl")), "its own\n");
    assert_eq!(read(&own("history.jsonl")), "its own\n");
    assert_eq!(
        read(&world.system(".claude/projects/-a/1.jsonl")),
        "usual\n"
    );
    assert_eq!(read(&world.system(".claude/history.jsonl")), "usual\n");
    assert_eq!(read(&own("CLAUDE.md")), "its memory\n");
    assert_eq!(
        parsed(&own("settings.json")),
        json!({"model": "haiku", "theme": "dark"})
    );
    assert!(world.sharing.keeps_own_history(&account));
    assert!(!world.sharing.shares_history(&account));
}

#[test]
fn only_a_folder_that_orcxide_made_is_shared_with() {
    let world = World::new("theirs");
    put(
        &world.system(".claude/settings.json"),
        "{\"model\":\"opus\"}",
    );
    let theirs = world.root.join("claude-work");
    fs::create_dir_all(&theirs).expect("directory");
    let mut account = world.account("claude");
    account.directory.clone_from(&theirs);
    world.prepare(&account);
    assert_eq!(fs::read_dir(&theirs).expect("read").count(), 0);

    // Nor one that is a link to another folder, nor the usual one itself.
    let linked = world.root.join("accounts/claude/linked");
    fs::create_dir_all(linked.parent().expect("parent")).expect("directory");
    symlink(&theirs, &linked).expect("link");
    account.directory = linked;
    world.prepare(&account);
    assert_eq!(fs::read_dir(&theirs).expect("read").count(), 0);
}

#[test]
fn a_codex_account_shares_sessions_and_databases_and_can_stop() {
    let world = World::new("codex");
    put(&world.system(".codex/sessions/2026/1.jsonl"), "one\n");
    put(&world.system(".codex/auth.json"), "secret\n");
    put(&world.system(".codex/AGENTS.md"), "rules\n");
    put(&world.system(".codex/rules/default.rules"), "allow\n");
    put(
        &world.system(".codex/config.toml"),
        "model = \"a\"\nforced_login_method = \"api\"\n[mcp_servers.u]\ncommand = \"u\"\n",
    );
    let account = world.account("codex");
    let own = |path: &str| account.directory.join(path);
    put(
        &own("config.toml"),
        "[mcp_servers.mine]\ncommand = \"m\"\n[projects.\"/p\"]\ntrust_level = \"trusted\"\n",
    );
    world.prepare(&account);

    assert!(own("sessions").is_symlink() && own("thread-writer-locks").is_symlink());
    assert_eq!(read(&own("sessions/2026/1.jsonl")), "one\n");
    assert!(!own("auth.json").exists());
    assert_eq!(read(&own("AGENTS.md")), "rules\n");
    assert_eq!(read(&own("rules/_orcxide-global-default.rules")), "allow\n");
    let config: toml::Table = toml::from_str(&read(&own("config.toml"))).expect("TOML");
    assert_eq!(config["model"].as_str(), Some("a"));
    assert_eq!(config.get("forced_login_method"), None);
    assert_eq!(config["mcp_servers"]["u"]["command"].as_str(), Some("u"));
    assert_eq!(config["mcp_servers"]["mine"]["command"].as_str(), Some("m"));
    assert_eq!(
        config["projects"]["/p"]["trust_level"].as_str(),
        Some("trusted")
    );
    assert_eq!(
        config["sqlite_home"].as_str(),
        world.sharing.system.codex.to_str()
    );

    // Turned off: empty folders of its own, and what was shared stays where it is.
    assert_eq!(world.sharing.prepare(&account, false), Vec::<String>::new());
    assert!(!own("sessions").is_symlink());
    assert_eq!(fs::read_dir(own("sessions")).expect("read").count(), 0);
    assert_eq!(read(&world.system(".codex/sessions/2026/1.jsonl")), "one\n");
    assert!(!read(&own("config.toml")).contains("sqlite_home"));
    // On again, the empty folders give way once more.
    world.prepare(&account);
    assert!(own("sessions").is_symlink());
}

#[test]
fn a_codex_account_with_history_keeps_all_of_it_private() {
    let world = World::new("codex-own");
    put(&world.system(".codex/sessions/2026/1.jsonl"), "usual\n");
    let account = world.account("codex");
    let own = |path: &str| account.directory.join(path);
    put(&own("archived_sessions/2.jsonl"), "its own\n");
    world.prepare(&account);
    assert!(!own("sessions").exists() && !own("archived_sessions").is_symlink());
    assert_eq!(read(&own("archived_sessions/2.jsonl")), "its own\n");
    assert!(!own("config.toml").exists());
    assert!(world.sharing.keeps_own_history(&account));
}

#[test]
fn removing_the_folder_of_an_account_leaves_the_shared_history() {
    let world = World::new("removed");
    put(&world.system(".claude/projects/-a/1.jsonl"), "one\n");
    let account = world.account("claude");
    world.prepare(&account);
    fs::remove_dir_all(&account.directory).expect("removed");
    assert_eq!(read(&world.system(".claude/projects/-a/1.jsonl")), "one\n");
}
