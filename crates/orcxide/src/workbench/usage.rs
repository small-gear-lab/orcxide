//! The line under each workspace in the list: ports, processes and size.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::*;
use orcxide_core::{Listener, Running, TICKS_PER_SECOND, disk_use, scan};

use super::Workbench;
use crate::i18n::trf;

/// How often processes are read.
const EVERY: Duration = Duration::from_secs(3);
/// Directories are large; their size is read less often.
const SIZES_EVERY: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct Usage {
    running: HashMap<PathBuf, Running>,
    /// Percent of one processor, between the last two readings.
    busy: HashMap<PathBuf, u64>,
    sizes: HashMap<PathBuf, u64>,
    read: Option<Instant>,
    sized: Option<Instant>,
    external: Vec<Listener>,
    pub(super) ports: super::ports::Ports,
    pub(super) resources: super::resources::Resources,
}

impl Usage {
    /// How many ports are listened to in all workspaces.
    pub(super) fn ports(&self) -> usize {
        self.running
            .values()
            .map(|running| running.ports.len())
            .sum()
    }

    /// The workspaces in which a program runs.
    pub(super) fn running_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.running.keys()
    }

    pub(super) fn memory_of(&self, path: &PathBuf) -> u64 {
        self.running.get(path).map_or(0, |running| running.memory)
    }

    /// Percent of one processor.
    pub(super) fn busy_of(&self, path: &PathBuf) -> u64 {
        self.busy.get(path).copied().unwrap_or(0)
    }

    /// The workspaces that listen on a port, with those ports.
    pub(super) fn workspaces_with_ports(&self) -> impl Iterator<Item = (&PathBuf, &[Listener])> {
        self.running
            .iter()
            .filter(|(_, running)| !running.listeners.is_empty())
            .map(|(path, running)| (path, running.listeners.as_slice()))
    }

    /// The ports of no workspace.
    pub(super) fn external_ports(&self) -> &[Listener] {
        &self.external
    }

    /// The ports listened to in a workspace, as `:3000 :5173`.
    pub(super) fn ports_of(&self, path: &PathBuf) -> Option<String> {
        let ports = &self.running.get(path)?.ports;
        let listed: Vec<String> = ports.iter().map(|p| format!(":{p}")).collect();
        (!listed.is_empty()).then(|| listed.join(" "))
    }

    /// Whether a program was seen running in a workspace.
    pub(super) fn is_running(&self, path: &PathBuf) -> bool {
        self.running.contains_key(path)
    }

    /// The size on disk, once it was measured.
    pub(super) fn size(&self, path: &PathBuf) -> Option<String> {
        self.sizes.get(path).map(|size| bytes(*size))
    }

    /// What listens in a workspace.
    pub(super) fn listeners_of(&self, path: &PathBuf) -> &[Listener] {
        self.running
            .get(path)
            .map_or(&[], |running| running.listeners.as_slice())
    }

    /// What the list shows under a workspace.
    pub(super) fn line(&self, path: &PathBuf, ports: bool, rest: bool) -> Option<String> {
        let mut said = Vec::new();
        if let Some(running) = self.running.get(path) {
            if ports && !running.ports.is_empty() {
                let listed: Vec<String> = running.ports.iter().map(|p| format!(":{p}")).collect();
                said.push(listed.join(" "));
            }
            if rest {
                said.push(trf(
                    "{} proc {} {}%",
                    &[
                        &running.processes.to_string(),
                        &bytes(running.memory),
                        &self.busy.get(path).copied().unwrap_or_default().to_string(),
                    ],
                ));
            }
        }
        if let Some(size) = self.sizes.get(path).filter(|_| rest) {
            said.push(bytes(*size));
        }
        (!said.is_empty()).then(|| said.join(" · "))
    }

    fn take(&mut self, found: HashMap<PathBuf, Running>) {
        let elapsed = self
            .read
            .map_or(0, |at| u64::try_from(at.elapsed().as_millis()).unwrap_or(0));
        self.busy = found
            .iter()
            .filter_map(|(path, now)| {
                let before = self.running.get(path)?;
                let spent: u64 = now
                    .ticks
                    .iter()
                    .filter_map(|(pid, ticks)| Some(ticks.saturating_sub(*before.ticks.get(pid)?)))
                    .sum();
                let percent = (spent * 100 * 1000).checked_div(TICKS_PER_SECOND * elapsed)?;
                Some((path.clone(), percent))
            })
            .collect();
        self.running = found;
        self.read = Some(Instant::now());
    }
}

pub(super) fn bytes(count: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    let mut unit = 0;
    let mut tenths = count / 100;
    while tenths >= 10_000 && unit < UNITS.len() - 1 {
        tenths /= 1000;
        unit += 1;
    }
    if tenths < 100 {
        format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
    } else {
        format!("{} {}", tenths / 10, UNITS[unit])
    }
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn usage_line(&self, path: &PathBuf) -> Option<String> {
        self.usage.line(path, true, true)
    }

    pub(super) fn listed_paths(&self) -> Vec<PathBuf> {
        self.sidebar
            .projects
            .iter()
            .flat_map(|project| project.worktrees.iter().map(|w| w.path.clone()))
            .collect()
    }

    /// Read again and again while the window lives.
    pub(super) fn watch_usage(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let _ = this.update_in(cx, |this, window, cx| this.poll_usage_limits(window, cx));
                if Self::read_usage(&this, cx).await.is_err() {
                    break;
                }
                cx.background_executor().timer(EVERY).await;
            }
        })
        .detach();
    }

    /// One reading; an error when the window is gone.
    // It runs on the thread of the window, which is what `AsyncWindowContext` is for.
    #[allow(clippy::future_not_send)]
    pub(super) async fn read_usage(
        this: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> Result<()> {
        let (paths, sizes_due) = this.update(cx, |this, _| {
            let due = !this.sidebar.hidden
                && this
                    .usage
                    .sized
                    .is_none_or(|at| at.elapsed() >= SIZES_EVERY);
            (this.listed_paths(), due && !this.listed_paths().is_empty())
        })?;
        let watched = paths.clone();
        let found = cx.background_spawn(async move { scan(&watched) }).await;
        this.update_in(cx, |this, window, cx| {
            this.usage.external = found.external;
            this.usage.take(found.running);
            this.check_forwards();
            this.read_terminals(window, cx);
            if this.side == Some(super::side::Side::Ports) {
                this.detect_ports(true, window, cx);
            }
            this.look_up_pulls(cx);
            this.probe_servers(cx);
            cx.notify();
        })?;
        if sizes_due {
            this.update(cx, |this, _| this.usage.sized = Some(Instant::now()))?;
            for path in &paths {
                // A workspace inside another counts for itself only.
                let without: Vec<PathBuf> = paths
                    .iter()
                    .filter(|other| *other != path && other.starts_with(path))
                    .cloned()
                    .collect();
                let measured = path.clone();
                let size = cx
                    .background_spawn(async move { disk_use(&measured, &without) })
                    .await;
                this.update(cx, |this, cx| {
                    this.usage.sizes.insert(path.clone(), size);
                    cx.notify();
                })?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::bytes;

    #[test]
    fn sizes_are_short() {
        assert_eq!(bytes(0), "0.0 kB");
        assert_eq!(bytes(1500), "1.5 kB");
        assert_eq!(bytes(120_000_000), "120 MB");
        assert_eq!(bytes(1_230_000_000), "1.2 GB");
    }
}
