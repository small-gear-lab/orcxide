// What counts as background work of Claude Code is ported from Orca (https://github.com/stablyai/orca), commit
// e00f8a7b6:
//   src/shared/agent-hook-listener/providers/claude/background-tasks/claude-background-task-inventory.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A turn of Claude Code that ends while its shells or monitors still run is not done: it is monitoring them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::status::Status;

/// The statuses that say a task is over. Any other holds the turn.
const OVER: [&str; 19] = [
    "idle",
    "done",
    "success",
    "succeeded",
    "complete",
    "completed",
    "finished",
    "failed",
    "error",
    "terminated",
    "exited",
    "aborted",
    "expired",
    "skipped",
    "crashed",
    "killed",
    "cancelled",
    "canceled",
    "timed_out",
];

/// Claude keeps the monitors of its artifacts open all session and does not count them as its own work.
const AMBIENT: [&str; 2] = ["live updates for artifact ", "presence on artifact "];

/// Where what is monitored is named, beside the status.
pub fn monitoring_file(status_file: &Path) -> PathBuf {
    status_file.with_extension("monitoring")
}

/// The name of the first shell-like task that still runs. Agents have rows of their own, and a worker that waits for
/// its messages is not work of its own.
fn running(payload: &Value) -> Option<String> {
    let tasks = payload.get("background_tasks")?.as_array()?;
    tasks.iter().find_map(|task| {
        let field = |name| {
            task.get(name)
                .and_then(Value::as_str)
                .map_or_default(str::trim)
        };
        let kind = field("type").to_ascii_lowercase();
        let status = field("status").to_ascii_lowercase();
        let ambient = kind == "monitor"
            && AMBIENT
                .iter()
                .any(|start| field("description").starts_with(start));
        let agent = matches!(kind.as_str(), "local_agent" | "subagent" | "teammate");
        let command = field("command");
        let waits = command.contains("orchestration check") && command.contains("--wait");
        if ambient || agent || waits || OVER.contains(&status.as_str()) {
            return None;
        }
        let name = [command, field("description")]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or("background task");
        Some(name.lines().next().unwrap_or_default().to_owned())
    })
}

/// The status to tell for `state`, which `event` told, given the work that runs behind it.
pub fn keep(
    status_file: &Path,
    event: &str,
    payload: &Value,
    state: &'static str,
) -> io::Result<&'static str> {
    let file = monitoring_file(status_file);
    // The reminder that it waits for input comes also while it monitors.
    if event == "Notification" && state == "done" && file.exists() {
        return Ok("working");
    }
    if matches!(event, "Stop" | "StopFailure")
        && let Some(name) = running(payload)
    {
        fs::write(&file, name)?;
        return Ok("working");
    }
    match fs::remove_file(&file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(state),
    }
}

/// What a terminal that is said to work monitors, when that is all it does.
pub fn monitored(status_file: &Path) -> Option<String> {
    fs::read_to_string(monitoring_file(status_file)).ok()
}

/// What the agent monitors whose terminal is said to be `status` and writes to `status_file`.
pub fn while_working(status: Status, status_file: Option<&Path>) -> Option<String> {
    status_file
        .filter(|_| status == Status::Working)
        .and_then(monitored)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::monitored;
    use crate::status::report_hook;

    #[test]
    fn a_turn_that_leaves_shells_running_is_not_done() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-monitoring-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("directory");
        let file = directory.join("status");
        let say = |event: &str, payload: serde_json::Value| {
            report_hook(&file, "claude", event, &payload.to_string()).expect("told");
            fs::read_to_string(&file).unwrap_or_default()
        };
        let shell = json!({"background_tasks": [
            {"id": "a", "type": "shell", "status": "running", "command": "npm run dev"}
        ]});
        assert!(say("Stop", shell).starts_with("working"));
        assert_eq!(monitored(&file).as_deref(), Some("npm run dev"));
        let idle = json!({"notification_type": "idle_prompt"});
        assert!(say("Notification", idle).starts_with("working"));
        let over = json!({"background_tasks": [
            {"id": "a", "type": "shell", "status": "completed", "command": "npm run dev"},
            {"type": "monitor", "status": "running", "description": "presence on artifact x"},
            {"type": "shell", "status": "running", "command": "orcxide orchestration check --wait"}
        ]});
        assert!(say("Stop", over).starts_with("done"));
        assert_eq!(monitored(&file), None);
        let _ = fs::remove_dir_all(&directory);
    }
}
