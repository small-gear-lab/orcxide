// Installing the hooks of an agent that appeared after the last pass, before it is started, follows Orca
// (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/main/agent-hooks/installation/managed-agent-hook-launch-reconcile.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Hooks go to the agents that are installed when they are put in. An agent that was not found then is given its
//! hooks when it is started, on this machine or on an SSH host, and the start waits for that.

use std::path::PathBuf;

use gpui_kit::{Context, Window};
use orcxide_core::AGENTS;

use super::Workbench;
use crate::agent_hooks::AGENTS_WITH_FILES;
use crate::config::AgentsConfig;
use crate::i18n::trf;
use crate::launch::Launch;

impl Workbench {
    fn hooks_wanted(&self, agent: &str) -> bool {
        self.agents.status_hooks && !self.agents.without_hooks().iter().any(|id| id == agent)
    }

    /// Note which agents with hooks are not on this machine now.
    pub(super) fn note_missing_agents(&mut self) {
        let search = self.hook_search_path();
        self.hosts.missing_here = AGENTS_WITH_FILES
            .into_iter()
            .filter(|id| !here(id, &search))
            .collect();
    }

    // Ported from `src/renderer/src/components/agent-hooks/AgentHookNotices.tsx` of Orca
    // (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
    // licenses/orca-MIT.txt.
    /// Say what could not be done with the hooks of agents (Orca's `AgentHookNotices`).
    pub(super) fn say_hook_failures(&mut self, cx: &mut Context<Self>) {
        let failed = match self.hosts.hook_failures.lock() {
            Ok(mut failures) => std::mem::take(&mut *failures),
            Err(_) => return,
        };
        if !failed.is_empty() {
            self.sidebar.report_hooks(failed.join("\n"));
            cx.notify();
        }
    }

    /// Have what could not be done with the hooks done again (Orca's "Try again").
    pub(super) fn retry_hooks(&mut self, cx: &mut Context<Self>) {
        self.sidebar.problem = None;
        // Every host is asked again, and says again what fails.
        self.hosts.hooked.clear();
        self.hosts.hooks_said.clear();
        self.install_hooks();
        if let Some(home) = self.hosts.untrusted.take() {
            self.trust_codex(home);
        }
        cx.notify();
    }

    /// Trust the hooks of orcxide in the Codex home `home`, and say when that cannot be done.
    pub(super) fn trust_codex(&mut self, home: PathBuf) {
        let Some(places) = &self.hook_places else {
            return;
        };
        if let Err(error) = crate::agent_trust::trust_codex_hooks(places, &home) {
            eprintln!("orcxide: Codex hooks: {error}");
            self.hooks_failed("codex", &error);
            self.hosts.untrusted = Some(home);
        }
    }

    fn hooks_failed(&mut self, agent: &str, error: &str) {
        self.sidebar.report_hooks(trf(
            "Couldn’t turn on live status for {}",
            &[&format!("{agent}: {error}")],
        ));
    }

    /// Give the agent of `launch` its hooks, when it was not found the last time and is there now.
    pub(super) fn hooks_before_start(&mut self, launch: &mut Launch) {
        self.plugin_before_start(launch);
        let (Some(places), Some(id), None) = (&self.hook_places, launch.id, &launch.host) else {
            return;
        };
        // Codex is given its hooks on the command line of the run.
        if id == "codex" || !self.hosts.missing_here.contains(id) || !self.hooks_wanted(id) {
            return;
        }
        if !here(id, &self.hook_search_path()) {
            return;
        }
        match crate::agent_hooks::apply(places, id, true) {
            Ok(()) => {
                self.hosts.missing_here.remove(id);
            }
            Err(error) => self.hooks_failed(id, &error),
        }
    }

    /// The plugin of `OpenCode` 1 and of `MiMo` Code is named to the terminals when the window starts, for those that
    /// are installed then; one that appeared later is named to its own start.
    fn plugin_before_start(&mut self, launch: &mut Launch) {
        let (Some(places), Some(id @ ("opencode" | "mimo-code")), None) =
            (&self.hook_places, launch.id, &launch.host)
        else {
            return;
        };
        let given = crate::agent_hooks::environment();
        let variable = if id == "opencode" {
            "OPENCODE_CONFIG_DIR"
        } else {
            "MIMOCODE_CONFIG_DIR"
        };
        if !self.hooks_wanted(id) || given.iter().any(|(name, _)| name == variable) {
            return;
        }
        if let Err(error) = crate::agent_hooks::give_to(places, launch) {
            self.hooks_failed(id, &error);
        }
    }

    /// Start `launch`; for an agent of a host that was not found there, its hooks are put in first.
    pub(super) fn start_when_hooked(
        &mut self,
        launch: Launch,
        resumed: bool,
        chosen: Option<&AgentsConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waited = launch.host.as_ref().and_then(|place| {
            let agent = place.agent.as_deref()?;
            let last = self.hosts.hooked.get(&place.host)?;
            let missing = last.done && last.missing.contains(agent) && self.hooks_wanted(agent);
            missing.then(|| place.host.clone())
        });
        let hooking = waited.and_then(|host| self.hook_host(host, cx));
        let Some(hooking) = hooking else {
            self.start_launch_now(launch, resumed, chosen, window, cx);
            return;
        };
        let asked_in = self.workspace().path.clone();
        let chosen = chosen.cloned();
        cx.spawn_in(window, async move |this, cx| {
            // A host that cannot be changed still starts its agent, which then reports less.
            hooking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let start = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.start_launch_now(launch, resumed, chosen.as_ref(), window, cx);
                };
                // In the workspace it was asked for in, and without taking the user from where they went.
                match asked_in.filter(|path| this.workspace().path.as_ref() != Some(path)) {
                    Some(path) => this.in_home(&path, window, cx, start),
                    None => start(this, window, cx),
                }
            });
        })
        .detach();
    }
}

/// Whether the command of the agent `id` is on `search`.
fn here(id: &str, search: &std::ffi::OsStr) -> bool {
    AGENTS
        .iter()
        .any(|agent| agent.id == id && agent.installed(search).is_some())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use gpui_kit::TestAppContext;

    use super::*;
    use crate::agent_hooks::Places;

    #[gpui_kit::test]
    fn an_agent_installed_after_the_hooks_were_put_in_is_given_them_at_its_start(
        cx: &mut TestAppContext,
    ) {
        let root = std::env::temp_dir().join(format!("orcxide-late-agent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (bin, home) = (root.join("bin"), root.join("home"));
        fs::create_dir_all(&bin).expect("bin");
        let settings = home.join(".gemini/settings.json");
        let launch = Launch {
            id: Some("gemini"),
            directory: None,
            key: Some("gemini".to_owned()),
            name: "Gemini".to_owned(),
            program: bin.join("gemini"),
            arguments: Vec::new(),
            head: 0,
            environment: Vec::new(),
            mcp_servers: Vec::new(),
            prompt: None,
            host: None,
            custom: None,
        };
        let (view, cx) = crate::workbench::tests::workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |this, _| {
                this.hook_places = Some(Places {
                    home: home.clone(),
                    config: home.join(".config"),
                    variables: std::collections::BTreeMap::new(),
                });
                this.agent_path = Some(bin.clone().into_os_string());
                this.note_missing_agents();
                this.hooks_before_start(&mut launch.clone());
                assert!(!settings.exists(), "it is not installed yet");

                let program = bin.join("gemini");
                fs::write(&program, "#!/bin/sh\n").expect("program");
                fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("mode");
                this.agents.status_hooks_off = vec!["gemini".to_owned()];
                this.hooks_before_start(&mut launch.clone());
                assert!(!settings.exists(), "its hooks are off");
                this.agents.status_hooks_off.clear();
                this.hooks_before_start(&mut launch.clone());
                assert!(settings.exists());
                assert!(!this.hosts.missing_here.contains("gemini"));
            });
        });
        let _ = fs::remove_dir_all(&root);
    }
}
