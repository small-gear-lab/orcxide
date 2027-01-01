//! Context summaries that an agent prepares while it works.
//!
//! What is set for each agent, and when, is that of Orca (<https://github.com/stablyai/orca>), commit 219953a35,
//! `src/main/claude/structured/launch/claude-background-compaction.ts`,
//! `src/main/codex/structured/launch/codex-background-compaction.ts` and
//! `src/main/opencode/opencode-inline-config.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::{Value, json};

const CLAUDE_KEY: &str = "precomputeCompactionEnabled";

/// The settings that Claude Code is started with; none when a file of the user turns the summaries off, which stays.
pub fn claude(wanted: bool, claude_dir: Option<&Path>, directory: &Path) -> Option<String> {
    let turned_off = |file: std::path::PathBuf| {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .is_some_and(|settings| settings[CLAUDE_KEY] == false)
    };
    let project = directory.join(".claude");
    let files = [
        claude_dir.map(|dir| dir.join("settings.json")),
        Some(project.join("settings.json")),
        Some(project.join("settings.local.json")),
    ];
    if wanted && files.into_iter().flatten().any(turned_off) {
        return None;
    }
    Some(json!({ CLAUDE_KEY: wanted }).to_string())
}

/// Whether the dotted `version` is at least `first`.
fn reaches(version: &str, first: [u64; 3]) -> bool {
    let mut parts = version
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .map(|part| part.parse::<u64>().ok());
    let found = [(); 3].map(|()| parts.next().flatten());
    found.iter().all(Option::is_some) && found.map(Option::unwrap_or_default) >= first
}

/// Whether the Codex that calls itself `user_agent`, as `codex_cli_rs/0.163.0 (…)`, can summarize as it goes.
pub fn codex_can(user_agent: &str) -> bool {
    let product = user_agent.split_whitespace().next().unwrap_or_default();
    product
        .split_once('/')
        .is_some_and(|(_, version)| reaches(version, [0, 163, 0]))
}

/// What a thread of Codex is configured with. `config` is what `config/read` answered, if it did: a limit of the
/// user's own is kept to, and without one the summary begins near the usual limit instead of at 65 %.
pub fn codex(config: Option<&Value>) -> Value {
    let usual_limit = config
        .and_then(|read| read.get("config"))
        .is_some_and(|c| c.is_object() && c["model_auto_compact_token_limit"].is_null());
    let feature = if usual_limit {
        json!({"enabled": true, "model_async_compact_threshold_percent": 85})
    } else {
        json!(true)
    };
    json!({"features.async_compaction": feature, "suppress_unstable_features_warning": true})
}

/// `OPENCODE_CONFIG_CONTENT` that turns off what `OpenCode` 2.3.1 and later do of themselves; none for an older one,
/// for which nothing is to be said, and when what is there cannot be added to.
pub fn opencode_off(version: &str, content: Option<&str>) -> Option<String> {
    let version = version.split_whitespace().last().unwrap_or_default();
    if !reaches(version, [2, 3, 1]) {
        return None;
    }
    let content = content.filter(|c| !c.trim().is_empty()).unwrap_or("{}");
    let mut config: Value = serde_json::from_str(content).ok()?;
    let compaction = config
        .as_object_mut()?
        .entry("compaction")
        .or_insert(json!({}));
    compaction
        .as_object_mut()?
        .insert("background".to_owned(), false.into());
    Some(config.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{claude, codex, codex_can, opencode_off};

    #[test]
    fn a_file_that_turns_it_off_stays_in_force() {
        let root = std::env::temp_dir().join(format!("orcxide-compaction-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".claude")).expect("directory");
        let on = || claude(true, None, &root);
        assert_eq!(
            on().as_deref(),
            Some(r#"{"precomputeCompactionEnabled":true}"#)
        );
        let file = root.join(".claude/settings.local.json");
        std::fs::write(file, r#"{"precomputeCompactionEnabled":false}"#).expect("write");
        assert_eq!(on(), None);
        assert!(claude(false, None, &root).expect("said").contains("false"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_codex_and_opencode_are_told() {
        assert!(codex_can("codex_cli_rs/0.163.0 (Linux)"));
        assert!(!codex_can("codex_cli_rs/0.162.9") && !codex_can("codex"));
        let usual = json!({"config": {}});
        assert_eq!(
            codex(Some(&usual))["features.async_compaction"]["model_async_compact_threshold_percent"],
            85
        );
        let own = json!({"config": {"model_auto_compact_token_limit": 5}});
        assert_eq!(codex(Some(&own))["features.async_compaction"], true);
        assert_eq!(codex(None)["features.async_compaction"], true);
        assert_eq!(
            opencode_off("opencode 2.3.1", Some(r#"{"compaction":{"auto":true}}"#)).as_deref(),
            Some(r#"{"compaction":{"auto":true,"background":false}}"#)
        );
        assert_eq!(opencode_off("2.3.0", None), None);
        assert_eq!(opencode_off("2.4.0", Some("[1]")), None);
    }
}
