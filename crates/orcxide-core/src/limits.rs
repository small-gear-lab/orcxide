//! How much of the limits of an account is used, from what the agents themselves leave on this machine.
//! No credential is read and nothing is asked of a service.

use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::Path;

use serde_json::Value;

use crate::sessions::transcripts;

/// How many of the latest sessions of Codex are looked into.
const LOOKED_INTO: usize = 5;

/// One window of time in which use is limited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limit {
    /// How long the window is.
    pub minutes: u64,
    pub used_percent: f64,
    /// When it starts again, in seconds since 1970.
    pub resets: Option<u64>,
}

fn limit(window: &Value, minutes: Option<u64>, used: &str) -> Option<Limit> {
    Some(Limit {
        minutes: minutes.or_else(|| window.get("window_minutes")?.as_u64())?,
        used_percent: window.get(used)?.as_f64()?.clamp(0.0, 100.0),
        resets: window.get("resets_at").and_then(Value::as_u64),
    })
}

/// From the `rate_limits` that Claude Code gives its status line.
#[must_use]
pub fn claude_limits(json: &str) -> Vec<Limit> {
    let value: Value = serde_json::from_str(json).unwrap_or_default();
    [("five_hour", 5 * 60), ("seven_day", 7 * 24 * 60)]
        .into_iter()
        .filter_map(|(name, minutes)| limit(value.get(name)?, Some(minutes), "used_percentage"))
        .collect()
}

/// What the last session of Codex that knows says.
#[must_use]
pub fn codex_limits(codex: &Path) -> Vec<Limit> {
    let mut files = Vec::new();
    transcripts(&codex.join("sessions"), 3, &mut files);
    files.sort_by(|a, b| b.cmp(a));
    files
        .into_iter()
        .take(LOOKED_INTO)
        .map(|(_, file)| last_of(&file))
        .find(|limits| !limits.is_empty())
        .unwrap_or_default()
}

fn last_of(file: &Path) -> Vec<Limit> {
    let Ok(file) = fs::File::open(file) else {
        return Vec::new();
    };
    let mut last = Vec::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if !line.contains("\"rate_limits\"") {
            continue;
        }
        let value: Value = serde_json::from_str(&line).unwrap_or_default();
        let found: Vec<Limit> = ["primary", "secondary"]
            .into_iter()
            .filter_map(|name| {
                let window = value.pointer(&format!("/payload/rate_limits/{name}"))?;
                limit(window, None, "used_percent")
            })
            .collect();
        if !found.is_empty() {
            last = found;
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_of_both_agents_are_read() {
        let found = claude_limits(r#"{"five_hour":{"used_percentage":40,"resets_at":100}}"#);
        assert_eq!(
            found,
            [Limit {
                minutes: 300,
                used_percent: 40.0,
                resets: Some(100)
            }]
        );
        assert_eq!(claude_limits("nothing"), []);

        let root = std::env::temp_dir().join(format!("orcxide-limits-{}", std::process::id()));
        let day = root.join("sessions/2026/01/02");
        fs::create_dir_all(&day).expect("directory");
        let line = |used: u32| {
            format!(
                "{{\"payload\":{{\"rate_limits\":{{\"primary\":{{\"used_percent\":{used},\"window_minutes\":60}},\"secondary\":null}}}}}}\n"
            )
        };
        fs::write(day.join("a.jsonl"), line(1) + &line(2)).expect("write");
        let found = codex_limits(&root);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].minutes, found[0].resets), (60, None));
        assert!((found[0].used_percent - 2.0).abs() < f64::EPSILON);
        let _ = fs::remove_dir_all(&root);
    }
}
