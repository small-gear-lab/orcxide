//! `orcxide vm recipe doctor`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35e: `src/cli/specs/vm.ts` and
//! `src/cli/hosts/vm.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::path::Path;

use orcxide_core::recipes::{self, Check, CheckStatus, Mode, Ran, Run};
use orcxide_core::redact_secrets;
use serde_json::{Value, json};

use super::orca::{Call, Failure, Reply, SPEC, Spec, set_exit_code};

pub const SPECS: &[Spec] = &[Spec {
    path: "vm recipe doctor",
    summary: "Validate a per-workspace environment recipe without provisioning by default",
    usage: "vm recipe doctor <recipe-id> [--repo-path <path>] [--provision|--connect] [--json]",
    flags: "recipe-id repo-path provision connect",
    switches: "provision connect",
    positional: &["recipe-id"],
    notes: &[
        "Reads environmentRecipes from orca.yaml in the repo path, validates the selected recipe, and reports agent-friendly checks.",
        "This default mode is non-destructive and does not run the recipe command.",
        "Use --provision or --connect to run the recipe, validate its result, and run cleanup when configured.",
    ],
    examples: &[
        "orcxide vm recipe doctor cloud-sandbox",
        "orcxide vm recipe doctor cloud-sandbox --repo-path /path/to/repo --json",
        "orcxide vm recipe doctor cloud-sandbox --provision --json",
    ],
    run: doctor,
    ..SPEC
}];

/// The most characters of each stream of a step that are shown.
const SHOWN: usize = 16_000;

/// The start and the end of a long stream, with what is secret taken out.
fn capped(text: &str) -> String {
    let text = redact_secrets(text);
    let length = text.chars().count();
    if length <= SHOWN {
        return text;
    }
    let half = SHOWN / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(length - half).collect();
    let omitted = length - 2 * half;
    format!("{head}\n…[{omitted} chars omitted]…\n{tail}")
}

fn stage(ran: &Ran, parse_error: Option<&str>) -> Value {
    let mut stage = json!({"exitCode": ran.exit, "signal": ran.signal,
        "stdout": capped(&ran.stdout), "stderr": capped(&ran.stderr)});
    if let Some(error) = parse_error {
        stage["parseError"] = json!(error);
    }
    stage
}

/// Why a step failed by how it ended.
fn ended(run: &Run, mode: Mode, ran: &Ran) -> Option<String> {
    let step = match mode {
        Mode::Create => "Recipe",
        Mode::Suspend => "Suspend",
        Mode::Resume => "Resume",
        Mode::Destroy => "Destroy",
    };
    if ran.timed_out {
        let limit = run.recipe.timeout(mode).unwrap_or_default().as_secs();
        return Some(format!(
            "The recipe {} step did not finish within {}, so orcxide stopped it. Check the recipe output, or raise timeoutSeconds in orca.yaml if it needs longer.",
            mode.name(),
            lasted(limit)
        ));
    }
    match ran.exit {
        Some(0) => None,
        Some(code) => Some(format!("{step} exited with code {code}.")),
        None => Some(format!("{step} exited with code unknown.")),
    }
}

/// "15m", "1h 30m", "45s".
fn lasted(seconds: u64) -> String {
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    let parts = [
        (hours > 0).then(|| format!("{hours}h")),
        (minutes > 0).then(|| format!("{minutes}m")),
        (rest > 0 || seconds == 0).then(|| format!("{rest}s")),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// What to do about a recipe that did not bring its environment.
fn next_after(ran: &Ran) -> String {
    let said = redact_secrets(&ran.stderr);
    let mut said = said.trim().to_owned();
    if said.is_empty() {
        redact_secrets(&ran.stdout).trim().clone_into(&mut said);
    }
    if said.is_empty() {
        return "Check recipe stderr and ensure stdout contains the VM recipe result JSON."
            .to_owned();
    }
    let skipped = said.chars().count().saturating_sub(500);
    let last: String = said.chars().skip(skipped).collect();
    format!("Check recipe output. Last captured output: {last}")
}

/// Run the recipe, check its answer and clean up, adding what came of it to `checks`.
fn provision(
    run: &Run,
    checks: &mut Vec<Check>,
    transcript: &mut serde_json::Map<String, Value>,
) -> Result<(), Failure> {
    use CheckStatus::{Fail, Pass, Warn};
    let ran = run
        .step(Mode::Create, &run.recipe.create, "")
        .map_err(Failure::runtime)?;
    let answer = match ended(run, Mode::Create, &ran) {
        Some(why) => Err(why),
        None => recipes::result(&run.recipe, &ran.stdout),
    };
    let found = match answer {
        Ok(found) => found,
        Err(why) => {
            transcript.insert("provision".to_owned(), stage(&ran, Some(&why)));
            let next = next_after(&ran);
            checks.push(Check::new("recipe.provision", Fail, why, Some(&next)));
            return Ok(());
        }
    };
    transcript.insert("provision".to_owned(), stage(&ran, None));
    checks.push(Check::new(
        "recipe.provision",
        Pass,
        "Recipe ran successfully and produced a valid VM recipe result.",
        None,
    ));
    let message = format!("Recipe returned projectRoot: {}", found.project_root);
    checks.push(Check::new(
        "recipe.result.project_root",
        Pass,
        message,
        None,
    ));
    if !found.ssh {
        checks.push(Check::new(
            "recipe.result.connection",
            Warn,
            "Recipe returned an Orca server. orcxide connects to SSH environments only.",
            Some("Return a connection of type ssh."),
        ));
    }
    let Some(destroy) = &run.recipe.destroy else {
        checks.push(Check::new(
            "recipe.destroy.run",
            Warn,
            "Destroy was skipped because destroy is disabled or missing.",
            Some("Destroy any provider resources created by the doctor run manually."),
        ));
        return Ok(());
    };
    let input = run.payload(Mode::Destroy, Some(&found.result));
    let ran = run
        .step(Mode::Destroy, destroy, &input)
        .map_err(Failure::runtime)?;
    transcript.insert("destroy".to_owned(), stage(&ran, None));
    let passed = Check::new(
        "recipe.destroy.run",
        Pass,
        "Destroy action ran successfully after provisioning.",
        None,
    );
    let failed = |why: String| {
        let next = "Destroy provider resources manually, then fix the destroy action.";
        Check::new("recipe.destroy.run", Fail, why, Some(next))
    };
    checks.push(ended(run, Mode::Destroy, &ran).map_or(passed, failed));
    Ok(())
}

fn doctor(call: &Call) -> Result<Reply, Failure> {
    let id = call.required("recipe-id")?;
    let repository = call.optional("repo-path").map_or_else(
        || call.here.to_path_buf(),
        |path| call.here.join(Path::new(path)),
    );
    let (mut checks, recipe) = recipes::doctor(&repository, id);
    let mut transcript = serde_json::Map::new();
    if call.has("provision") || call.has("connect") {
        match recipe {
            Some(recipe) => {
                let run = Run::new(recipe, repository.clone());
                provision(&run, &mut checks, &mut transcript)?;
            }
            None => checks.push(Check::new(
                "recipe.provision.skipped",
                CheckStatus::Fail,
                "Provisioning was skipped because non-destructive doctor checks failed.",
                Some("Fix the failing checks before running --provision again."),
            )),
        }
    }
    let ok = checks.iter().all(|check| check.status != CheckStatus::Fail);
    if !ok {
        set_exit_code(1);
    }
    let repository = repository.display().to_string();
    let mut text = format!("recipe: {id}\nrepoPath: {repository}\nok: {ok}");
    for check in &checks {
        let status = check.status.name().to_uppercase();
        let _ = write!(text, "\n{status} {}: {}", check.id, check.message);
        if let Some(next) = &check.remediation {
            let _ = write!(text, "\n  next: {next}");
        }
    }
    for (label, name) in [("create", "provision"), ("destroy", "destroy")] {
        let Some(stage) = transcript.get(name) else {
            continue;
        };
        let end = stage["exitCode"]
            .as_i64()
            .or_else(|| stage["signal"].as_i64());
        let end = end.map_or_else(|| "unknown".to_owned(), |end| end.to_string());
        let _ = write!(text, "\n--- {label} (exit {end}) ---");
        if let Some(error) = stage["parseError"].as_str() {
            let _ = write!(text, "\nparseError: {error}");
        }
        for stream in ["stdout", "stderr"] {
            if let Some(said) = stage[stream].as_str().filter(|s| !s.trim().is_empty()) {
                let _ = write!(text, "\n{stream}:\n{said}");
            }
        }
    }
    let checks: Vec<Value> = checks
        .iter()
        .map(|check| {
            let mut entry = json!({"id": check.id, "status": check.status.name(),
                "message": check.message});
            if let Some(next) = &check.remediation {
                entry["remediation"] = json!(next);
            }
            entry
        })
        .collect();
    let mut result = json!({"recipeId": id, "repoPath": repository, "ok": ok, "checks": checks});
    if !transcript.is_empty() {
        result["provisionTranscript"] = Value::Object(transcript);
    }
    Ok(Reply { result, text })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::super::orca::test_call;
    use super::*;

    #[test]
    fn a_recipe_is_checked_without_running_it_and_with() {
        let root = std::env::temp_dir().join(format!("orcxide-vm-doctor-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        fs::write(
            root.join("orca.yaml"),
            "environmentRecipes:\n  - id: box\n    name: A box\n    create: ./up.sh\n    destroy: ./down.sh\n",
        )
        .expect("yaml");
        let script = |name: &str, body: &str| {
            let path = root.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("mode");
        };
        script(
            "up.sh",
            r#"touch ran; echo 'token=hunter2' >&2
echo '{"schemaVersion":1,"connection":{"type":"ssh","projectRoot":"/w","target":{"label":"b","host":"h","port":22,"username":"u"}}}'"#,
        );
        script("down.sh", "cat > destroyed");
        let dir = root.display().to_string();
        let run = |words: &[&str]| {
            let call = test_call("vm recipe doctor", &root, words);
            doctor(&call).expect("checked")
        };
        let reply = run(&["box"]);
        assert_eq!(reply.result["ok"], true, "{}", reply.text);
        assert!(!root.join("ran").exists(), "nothing is run unasked");

        let reply = run(&["box", "--provision", "--repo-path", &dir]);
        assert_eq!(reply.result["ok"], true, "{}", reply.text);
        assert!(
            reply.text.contains("PASS recipe.destroy.run"),
            "{}",
            reply.text
        );
        assert!(!reply.text.contains("hunter2"), "{}", reply.text);
        let told = fs::read_to_string(root.join("destroyed")).expect("destroy ran");
        assert!(told.contains(r#""projectRoot":"/w""#), "{told}");

        let reply = run(&["none"]);
        assert_eq!(reply.result["ok"], false);
        assert!(reply.text.contains("FAIL recipe.exists"), "{}", reply.text);
        assert_eq!(lasted(5400), "1h 30m");
        let _ = fs::remove_dir_all(&root);
    }
}
