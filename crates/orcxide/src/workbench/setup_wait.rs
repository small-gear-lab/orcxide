// Keeping an agent waiting until the setup script of its new workspace has finished, and what its terminal says
// meanwhile, follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/agent-launch/startup/setup-agent-sequencing.ts
//   src/shared/workspace-setup/setup-agent-startup-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Wait for setup to complete before starting agent": the setup terminal writes its exit status into a marker, and
//! the agent's terminal waits for it. Both are processes of the terminal service, so closing the window changes
//! nothing.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::BackgroundExecutor;
use orcxide_terminal::SpawnOptions;

use super::Workbench;

/// As long as Orca waits.
const WAIT: Duration = Duration::from_hours(2);

/// Run as `bash -c GATE orcxide <marker> <program> <arguments>`.
const GATE: &str = include_str!("../../assets/setup-wait.sh");

/// `options`, started only once the setup that writes `marker` succeeded.
pub(super) fn gated(mut options: SpawnOptions, marker: &Path) -> SpawnOptions {
    if let Some((program, arguments)) = options.command.take() {
        let mut gate = vec![
            "-c".to_owned(),
            GATE.to_owned(),
            "orcxide".to_owned(),
            marker.to_string_lossy().into_owned(),
            program,
        ];
        gate.extend(arguments);
        options.command = Some(("bash".to_owned(), gate));
    }
    options
}

/// Whether the setup that writes `marker` succeeds in time.
pub(super) async fn succeeded(marker: &Path, timers: &BackgroundExecutor) -> bool {
    let every = Duration::from_secs(1);
    for _ in 0..WAIT.as_secs() {
        if let Ok(status) = std::fs::read_to_string(marker) {
            return status == "0";
        }
        timers.timer(every).await;
    }
    false
}

impl Workbench {
    /// Where the setup of a new workspace says how it ended.
    pub(super) fn setup_marker(&mut self) -> Option<PathBuf> {
        let mut marker = self.status_path()?.into_os_string();
        marker.push(".setup");
        Some(marker.into())
    }
}

#[cfg(test)]
mod tests;
