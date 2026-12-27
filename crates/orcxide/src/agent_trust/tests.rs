use std::collections::BTreeMap;

use orcxide_core::RepositorySettings;

use super::*;

fn scratch(name: &str) -> (PathBuf, ClaudeHome) {
    let root = std::env::temp_dir().join(format!("orcxide-agents-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("home")).expect("directory");
    fs::create_dir_all(root.join("work")).expect("directory");
    let claude = ClaudeHome {
        home: root.join("home"),
        config_directory: None,
        custom_oauth: false,
    };
    (fs::canonicalize(&root).expect("root"), claude)
}

fn text(file: &Path) -> String {
    fs::read_to_string(file).unwrap_or_default()
}

fn start(claude: &ClaudeHome, id: &str, directory: &Path) {
    before_start(claude, id, [], &[], directory).expect("trusted");
}

#[test]
fn every_agent_that_asks_is_told_of_the_folder_in_its_own_file() {
    let (root, claude) = scratch("each");
    let (home, work) = (claude.home.clone(), root.join("work"));
    let spelled = work.to_string_lossy().into_owned();
    fs::create_dir_all(home.join(".copilot")).expect("directory");
    fs::write(
        home.join(".copilot/config.json"),
        "// Managed by Copilot.\n{\"theme\":\"x\"}\n",
    )
    .expect("write");
    for id in [
        "codex",
        "cursor",
        "copilot",
        "qoder",
        "qwen-code",
        "antigravity",
        "kimi",
    ] {
        start(&claude, id, &work);
    }
    let codex = text(&home.join(".codex/config.toml"));
    assert!(
        codex.contains(&format!(
            "[projects.\"{spelled}\"]\ntrust_level = \"trusted\""
        )),
        "{codex}"
    );
    let copilot = text(&home.join(".copilot/config.json"));
    assert!(copilot.starts_with("// Managed by Copilot.\n"), "{copilot}");
    assert!(copilot.contains(&spelled) && copilot.contains("theme"));
    for file in [".qoder/settings.json", ".qwen/settings.json"] {
        let settings: Value = serde_json::from_str(&text(&home.join(file))).expect("JSON");
        assert_eq!(
            settings["permissions"]["trustDirectories"],
            json!([spelled])
        );
    }
    let slug = spelled.replace('/', "-");
    let cursor = format!(
        ".cursor/projects/{}/.workspace-trusted",
        slug.trim_matches('-')
    );
    assert!(text(&home.join(cursor)).contains(&spelled));
    assert!(text(&home.join(".gemini/antigravity-cli/settings.json")).contains(&spelled));
    let mut kimi = fs::read_dir(home.join(".kimi-code/workspace-trust")).expect("records");
    let record = kimi.next().expect("one").expect("entry");
    assert!(record.file_name().to_string_lossy().starts_with("wd_work_"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_home_is_not_trusted_and_a_refusal_stays() {
    let (root, claude) = scratch("broad");
    let home = claude.home.clone();
    for id in ["copilot", "qoder", "kimi", "claude"] {
        start(&claude, id, &home);
        start(&claude, id, &root);
    }
    assert!(!home.join(".copilot").exists() && !home.join(".claude.json").exists());
    let work = root.join("work");
    let refused = format!(
        "[projects.\"{}\"]\ntrust_level = \"untrusted\"\n",
        work.display()
    );
    fs::create_dir_all(home.join(".codex")).expect("directory");
    fs::write(home.join(".codex/config.toml"), &refused).expect("write");
    start(&claude, "codex", &work);
    assert_eq!(text(&home.join(".codex/config.toml")), refused);
    // A project that lets agents ask is left to them.
    let project = Repository {
        path: work.clone(),
        name: "work".to_owned(),
        folder: true,
        settings: RepositorySettings {
            agents_ask: true,
            ..RepositorySettings::default()
        },
    };
    before_start(&claude, "cursor", [&project], &[], &work).expect("left");
    assert!(!home.join(".cursor").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_hooks_of_codex_are_trusted_with_what_codex_would_hash() {
    let (root, claude) = scratch("hooks");
    let home = claude.home.join(".codex");
    let places = Places {
        home: claude.home.clone(),
        config: claude.home.join(".config"),
        variables: BTreeMap::new(),
    };
    // A hook of the user keeps its place before ours and is not trusted for them.
    fs::create_dir_all(&home).expect("directory");
    fs::write(
        home.join("hooks.json"),
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"theirs"}]}]}}"#,
    )
    .expect("write");
    fs::write(home.join("config.toml"), "# mine\nmodel = \"x\"\n").expect("write");
    assert!(!codex_hooks_trusted(&home));
    trust_codex_hooks(&places, &home).expect("trusted");
    assert!(codex_hooks_trusted(&home));
    let config = text(&home.join("config.toml"));
    assert!(config.starts_with("# mine\nmodel = \"x\"\n"), "{config}");
    let source = home.join("hooks.json");
    assert!(
        config.contains(&format!("{}:stop:1:0", source.display())),
        "{config}"
    );
    assert!(!config.contains(":stop:0:0"), "{config}");
    // Made as `computeCodexTrustedHash` of Orca makes it for the same hook.
    assert_eq!(
        codex_hash("stop", "true"),
        format!(
            "sha256:{}",
            hex(&Sha256::digest(
                br#"{"event_name":"stop","hooks":[{"async":false,"command":"true","timeout":600,"type":"command"}]}"#
            ))
        )
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_linked_worktree_is_trusted_with_its_checkout_unless_its_project_lets_agents_ask() {
    let (root, claude) = scratch("linked");
    let (checkout, linked) = (root.join("work"), root.join("linked"));
    fs::create_dir_all(checkout.join(".git/worktrees/linked")).expect("directory");
    fs::create_dir_all(&linked).expect("directory");
    let gitdir = checkout.join(".git/worktrees/linked");
    fs::write(
        linked.join(".git"),
        format!("gitdir: {}\n", gitdir.display()),
    )
    .expect("write");
    let file = claude.home.join(".claude.json");
    let mut project = Repository {
        path: checkout.clone(),
        name: "work".to_owned(),
        folder: false,
        settings: RepositorySettings::default(),
    };
    project.settings.agents_ask = true;
    before_start(&claude, "claude", [&project], &[], &linked).expect("left");
    assert!(!file.exists());
    project.settings.agents_ask = false;
    before_start(&claude, "claude", [&project], &[], &linked).expect("trusted");
    let kept: Value = serde_json::from_str(&text(&file)).expect("JSON");
    for folder in [&linked, &checkout] {
        let folder = folder.to_string_lossy();
        assert_eq!(
            kept["projects"][folder.as_ref()]["hasTrustDialogAccepted"],
            true
        );
    }
    let _ = fs::remove_dir_all(root);
}
