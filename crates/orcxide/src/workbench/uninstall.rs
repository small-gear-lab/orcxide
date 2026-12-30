// What the question names and what an uninstall says after follow Orca (https://github.com/stablyai/orca),
// commit ac959917b:
//   src/renderer/src/components/settings/advanced/uninstall/
//   src/main/uninstall/orca-uninstall-cleanup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Uninstall orcxide" in the settings: what it put outside itself is named, and taken away once agreed to.

use std::collections::BTreeSet;
use std::ffi::OsString;

use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::daemon_service::named;
use super::tray_icon::Leaving;
use crate::agent_hooks::Places;
use crate::cli::app;
use crate::i18n::tr;
use crate::uninstall;

/// The command and the entry of the desktop of the home whose agents get the hooks.
pub(super) fn app_places(places: &Places) -> app::Places {
    let data = places.variables.get("XDG_DATA_HOME").map(OsString::from);
    app::Places::new(&places.home, data)
}

impl Workbench {
    /// Name what an uninstall takes away, and ask.
    pub(super) fn ask_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only where the window also changes the files of the agents of this machine.
        let Some(places) = self.hook_places.clone() else {
            return;
        };
        let title = tr("Uninstall orcxide").to_owned();
        let ticket = self.next_id();
        let mut asked = Confirmation::new(title, Vec::new(), Vec::new(), ticket, cx);
        asked.waiting = true;
        asked.lines = vec![Line::Text(
            tr("Checking what orcxide installed…").to_owned(),
        )];
        self.ask_confirmation(asked, window, cx);
        let accounts = self.agents.accounts.clone();
        let hosts: Vec<String> = self.hooked_hosts().into_iter().collect();
        let service = self.sidebar.daemon.service.clone();
        let reading = cx.background_spawn(async move {
            (
                uninstall::hooked(&places, &accounts),
                app::installed(&app_places(&places)),
                service.map_or_else(|| Ok(Vec::new()), |service| service.terminals()),
            )
        });
        cx.spawn(async move |this, cx| {
            let (agents, files, sessions) = reading.await;
            let _ = this.update(cx, |this, cx| {
                let Some(asked) = this.confirmation.as_mut().filter(|c| c.ticket == ticket) else {
                    return;
                };
                let agents: Vec<String> = agents.into_iter().map(str::to_owned).collect();
                let files: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                let terminals: Vec<String> =
                    sessions.iter().flatten().map(named).collect::<Vec<_>>();
                let mut lines = listed("Agent hooks that will be removed: {}", &agents);
                lines.extend(listed("SSH hosts whose hooks will be removed: {}", &hosts));
                lines.extend(listed("Files that will be removed: {}", &files));
                lines.extend(listed("Terminals that will be ended: {}", &terminals));
                if lines.is_empty() {
                    let nothing = tr("Nothing outside the app to remove.");
                    lines.push(Line::Text(nothing.to_owned()));
                }
                let stay = tr("Projects, worktrees and orcxide settings stay.");
                lines.push(Line::Text(stay.to_owned()));
                let go = Choice::new("uninstall", "Uninstall", true, |this, window, cx| {
                    this.uninstall(window, cx);
                });
                asked.answerable(lines, vec![go]);
                cx.notify();
            });
        })
        .detach();
    }

    /// The SSH hosts that were given hooks, or have a terminal open.
    fn hooked_hosts(&self) -> BTreeSet<String> {
        let mut hosts = self.hosts_of_tabs();
        hosts.extend(self.hosts.hooked.keys().cloned());
        hosts
    }

    fn uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(places) = self.hook_places.clone() else {
            return;
        };
        // Off first, so that nothing puts the hooks back. It also takes them from the hosts with a terminal.
        self.write_setting("agents.status_hooks", Some(false.into()), window, cx);
        self.agents.status_hooks = false;
        let open = self.hosts_of_tabs();
        for host in self.hooked_hosts().difference(&open) {
            if let Some(hooking) = self.hook_host(host.clone(), cx) {
                hooking.detach();
            }
        }
        let accounts = self.agents.accounts.clone();
        let removing = cx.background_spawn(async move {
            let mut failed = uninstall::remove_hooks(&places, &accounts);
            let command = app_places(&places);
            if !app::installed(&command).is_empty()
                && let Err(error) = app::uninstall(&command)
            {
                failed.push(error);
            }
            failed
        });
        cx.spawn_in(window, async move |this, cx| {
            let failed = removing.await;
            let _ = this.update_in(cx, |this, window, cx| this.uninstalled(failed, window, cx));
        })
        .detach();
    }

    /// Say how it went. The terminals end with the program, which is left from here.
    fn uninstalled(&mut self, failed: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut lines: Vec<Line> = failed.into_iter().map(Line::Warning).collect();
        if lines.is_empty() {
            let removed = tr("Removed. Delete the app to finish.");
            lines.push(Line::Text(removed.to_owned()));
        }
        let off = tr(
            "Agent status is off. orcxide won’t add hooks again unless you turn it on in Settings → Agents.",
        );
        lines.push(Line::Text(off.to_owned()));
        lines.push(Line::Text(tr("Open terminals will close.").to_owned()));
        let quit = Choice::new(
            "uninstall-quit",
            "Quit orcxide",
            true,
            |this, window, cx| {
                this.tray.leaving = Leaving::Asking { stop: true };
                if this.may_close_window(window, cx) {
                    this.leave_program(cx);
                    if let Some(service) = &this.sidebar.daemon.service
                        && let Err(error) = service.stop()
                    {
                        eprintln!("orcxide: {error}");
                    }
                }
            },
        );
        let title = tr("Uninstall orcxide").to_owned();
        let ticket = self.next_id();
        let said = Confirmation::new(title, lines, vec![quit], ticket, cx).cancel_named("Close");
        self.ask_confirmation(said, window, cx);
    }
}
