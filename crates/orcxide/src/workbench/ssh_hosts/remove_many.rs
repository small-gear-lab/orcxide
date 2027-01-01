// Picking several hosts and removing them at once follows Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/settings/ssh/SshPaneToolbar.tsx
//   src/renderer/src/components/settings/ssh/targets/use-ssh-target-selection.ts
//   src/renderer/src/components/settings/ssh/targets/SshTargetDestructiveActions.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Hosts picked in the dialog of the connections, to be removed at once.

use gpui_kit::*;

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line, listed};
use super::super::dialog::button;
use super::{HostForm, Link};
use crate::i18n::{tr, trf};

impl Workbench {
    /// The added hosts, in the order in which they are listed.
    fn added_hosts(&self) -> Vec<String> {
        let added = self.hosts.targets.iter().map(|target| target.label.clone());
        added.collect()
    }

    /// Pick `host` or let it go; with shift, all from the one that was clicked last to it go the same way.
    pub(super) fn pick_host(&mut self, host: &str, shift: bool, cx: &mut Context<Self>) {
        let order = self.added_hosts();
        let Some(HostForm::Connections { picked, anchor, .. }) = &mut self.hosts.form else {
            return;
        };
        let pick = !picked.contains(host);
        let at = |label: &str| order.iter().position(|h| h == label);
        let range = anchor
            .as_deref()
            .filter(|_| shift)
            .and_then(at)
            .zip(at(host));
        let hosts = match range {
            Some((from, to)) => order[from.min(to)..=from.max(to)].to_vec(),
            None => vec![host.to_owned()],
        };
        for host in hosts {
            if pick {
                picked.insert(host);
            } else {
                picked.remove(&host);
            }
        }
        *anchor = Some(host.to_owned());
        cx.notify();
    }

    /// The hosts that are picked and still there.
    fn picked_hosts(&self) -> Vec<String> {
        let Some(HostForm::Connections { picked, .. }) = &self.hosts.form else {
            return Vec::new();
        };
        let mut hosts = self.added_hosts();
        hosts.retain(|host| picked.contains(host));
        hosts
    }

    /// What can be done with the picked hosts; nothing while none is.
    pub(super) fn picked_hosts_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let count = self.picked_hosts().len();
        if count == 0 {
            return None;
        }
        let all = self.added_hosts().len();
        let select = button(
            "select-all-hosts",
            trf("Select all {}", &[&all.to_string()]),
            false,
            cx,
        )
        .debug_selector(|| "select-all-hosts".to_owned())
        .on_click(cx.listener(|this, _, _, cx| {
            let every = this.added_hosts();
            if let Some(HostForm::Connections { picked, .. }) = &mut this.hosts.form {
                picked.extend(every);
                cx.notify();
            }
        }));
        let clear = button("clear-hosts", tr("Clear"), false, cx)
            .debug_selector(|| "clear-hosts".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(HostForm::Connections { picked, .. }) = &mut this.hosts.form {
                    picked.clear();
                    cx.notify();
                }
            }));
        let remove = button(
            "remove-hosts",
            trf("Remove {}", &[&count.to_string()]),
            false,
            cx,
        )
        .debug_selector(|| "remove-hosts".to_owned())
        .on_click(cx.listener(|this, _, window, cx| this.ask_hosts_removal(window, cx)));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .child(trf("{} selected", &[&count.to_string()])),
                )
                .child(select)
                .child(clear)
                .child(remove),
        )
    }

    /// Ask before the picked hosts are removed, naming them and what goes with them.
    fn ask_hosts_removal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.picked_hosts();
        if hosts.is_empty() {
            return;
        }
        let projects: Vec<String> = (self.remotes.iter())
            .filter(|r| hosts.contains(&r.host))
            .map(|r| format!("{} · {}", r.host, r.repository.display()))
            .collect();
        let terminals: Vec<String> = (hosts.iter())
            .flat_map(|host| self.terminals_anywhere_on(host, None, cx))
            .collect();
        let connected = (hosts.iter())
            .filter(|host| self.hosts.links.states.get(*host) == Some(&Link::Connected))
            .count();
        let count = hosts.len().to_string();
        let title = trf("Remove {} SSH hosts?", &[&count]);
        let mut lines = vec![Line::Text(
            tr("Hide these hosts from pickers across orcxide. “Add all” won’t restore them. Your ~/.ssh/config stays unchanged.")
                .to_owned(),
        )];
        lines.extend(listed("Hosts that are removed: {}", &hosts));
        if connected > 0 {
            lines.push(Line::Warning(trf(
                "{} hosts are connected. Their remote terminals will be closed.",
                &[&connected.to_string()],
            )));
        }
        lines.extend(listed("Projects that leave the list: {}", &projects));
        lines.extend(listed(
            "Terminals and agents that will be closed: {}",
            &terminals,
        ));
        let remove = Choice::new("remove", "Remove", true, move |this, window, cx| {
            // One after another: each writes the same file and closes terminals.
            for host in &hosts {
                this.remove_host(host, window, cx);
            }
        })
        .saying(Some(trf("Remove {}", &[&count])));
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }
}
