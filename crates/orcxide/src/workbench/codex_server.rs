// The warning about a Codex that shares a server, and its fix, are ported from Orca
// (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/renderer/src/components/terminal-pane/CodexSharedServerBanner.tsx
//   src/renderer/src/components/terminal-pane/CodexSharedServerFixDialog.tsx
//   src/renderer/src/components/terminal-pane/use-codex-shared-server-status.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is said over a terminal whose Codex shares the server of another, and what the fix does about it.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use orcxide_core::AGENTS;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::codex_server::{DISABLE, ENABLE_COMMAND, STOP, is_served, joins_shared_server, run};
use crate::i18n::{tr, trf};
use crate::launch::command_of;
use crate::layout::Id;

/// How long after a Codex is first seen in a pane it is looked at again: a client takes a moment to connect.
const LOOKS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(4),
    Duration::from_secs(10),
];

/// A Codex that was typed into a terminal.
pub(super) struct Watched {
    since: Instant,
    /// How many of [`LOOKS`] were taken.
    looked: usize,
    pub(super) joined: bool,
    dismissed: bool,
}

impl Workbench {
    /// Look whether a Codex that was typed into a terminal shares a server, a few times after it is first seen.
    pub(super) fn watch_codex_servers(&mut self, now: Instant, cx: &mut Context<Self>) {
        let warn = self.agents.codex_own_server && self.agents.codex_shared_server_warning;
        let panes = &self.panes;
        // What left the terminal is forgotten, and asked anew when another comes.
        let before = self.inbox.codex.len();
        self.inbox
            .codex
            .retain(|id, _| warn && panes.get(id).is_some_and(|p| p.recognised == Some("codex")));
        if self.inbox.codex.len() != before {
            cx.notify();
        }
        if !warn {
            return;
        }
        let Some(home) = self.codex_home() else {
            return;
        };
        let mut due = Vec::new();
        for (id, pane) in &self.panes {
            if pane.recognised != Some("codex") {
                continue;
            }
            let watched = self.inbox.codex.entry(*id).or_insert(Watched {
                since: now,
                looked: 0,
                joined: false,
                dismissed: false,
            });
            if LOOKS
                .get(watched.looked)
                .is_some_and(|at| now - watched.since >= *at)
            {
                watched.looked += 1;
                due.push(*id);
            }
        }
        for id in due {
            let words = self.panes[&id].view.read(cx).foreground();
            let joined = words.is_some_and(|words| joins_shared_server(&words)) && is_served(&home);
            self.note_codex_server(id, joined, cx);
        }
    }

    /// Take a pane for one whose Codex shares a server, without a real one.
    #[cfg(test)]
    pub(super) fn note_codex_shares(&mut self, id: Id, cx: &mut Context<Self>) {
        self.inbox.codex.insert(
            id,
            Watched {
                since: Instant::now(),
                looked: LOOKS.len(),
                joined: false,
                dismissed: false,
            },
        );
        self.note_codex_server(id, true, cx);
    }

    fn note_codex_server(&mut self, id: Id, joined: bool, cx: &mut Context<Self>) {
        if let Some(watched) = self.inbox.codex.get_mut(&id)
            && watched.joined != joined
        {
            watched.joined = joined;
            cx.notify();
        }
    }

    fn codex_home(&self) -> Option<PathBuf> {
        self.session_roots.as_ref().map(|roots| roots.codex.clone())
    }

    /// The banner over the pane `id`, when its Codex shares a server.
    pub(super) fn codex_server_banner(&self, id: Id, cx: &Context<Self>) -> Option<AnyElement> {
        let watched = self.inbox.codex.get(&id)?;
        if !watched.joined || watched.dismissed {
            return None;
        }
        let fix = Button::new("codex-server-fix")
            .debug_selector(|| "codex-server-fix".to_owned())
            .xsmall()
            .primary()
            .label(tr("Fix"))
            .on_click(cx.listener(|this, _, window, cx| this.ask_codex_server_fix(window, cx)));
        let never = Button::new("codex-server-never")
            .debug_selector(|| "codex-server-never".to_owned())
            .xsmall()
            .ghost()
            .label(tr("Don’t show again"))
            .on_click(cx.listener(|this, _, window, cx| {
                let off = Some(false.into());
                this.put_setting("agents.codex_shared_server_warning", off, window, cx);
            }));
        let dismiss = Button::new("codex-server-dismiss")
            .debug_selector(|| "codex-server-dismiss".to_owned())
            .xsmall()
            .ghost()
            .icon(IconName::Close)
            .tooltip(tr("Dismiss"))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(watched) = this.inbox.codex.get_mut(&id) {
                    watched.dismissed = true;
                    cx.notify();
                }
            }));
        let said = v_flex()
            .flex_1()
            .min_w_0()
            .child(tr(
                "This Codex is sharing a server with your other Codex tabs",
            ))
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Sessions may end unexpectedly, and agent status may be wrong.",
            )));
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .text_xs()
                .bg(cx.theme().muted)
                .debug_selector(|| "codex-server-banner".to_owned())
                .child(said)
                .child(fix)
                .child(never)
                .child(dismiss)
                .into_any_element(),
        )
    }

    /// Ask before sharing is turned off: it changes the settings of Codex, and stopping the server ends sessions.
    fn ask_codex_server_fix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = vec![
            Line::Text(tr("Turns off Codex server sharing, also outside orcxide.").to_owned()),
            Line::Warning(
                tr("Stopping the running server closes all Codex sessions using it, including outside orcxide.")
                    .to_owned(),
            ),
            Line::Heading(tr("To turn sharing back on, run:").to_owned()),
            Line::Item(ENABLE_COMMAND.to_owned()),
        ];
        let off = Choice::new(
            "codex-server-off",
            "Turn off sharing",
            false,
            |this, window, cx| this.fix_codex_server(false, window, cx),
        );
        let stop = Choice::new(
            "codex-server-stop",
            "Turn off and stop server",
            true,
            |this, window, cx| this.fix_codex_server(true, window, cx),
        );
        let ticket = self.next_id();
        let title = tr("Give each Codex tab its own server?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![off, stop], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn fix_codex_server(&mut self, stop: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.confirmation = None;
        self.focus_active(window, cx);
        let (Some(home), Some((program, head))) = (self.codex_home(), self.codex_command()) else {
            self.sidebar
                .report(tr("Couldn’t turn off sharing.").to_owned());
            cx.notify();
            return;
        };
        let done = cx.background_spawn(async move {
            let arguments = |rest: &[&str]| {
                let mut all: Vec<OsString> = head.iter().map(Into::into).collect();
                all.extend(rest.iter().map(Into::into));
                all
            };
            if !run(&program, &arguments(&DISABLE), &home) {
                return Err("Couldn’t turn off sharing.");
            }
            if stop && !run(&program, &arguments(&STOP), &home) {
                return Err("Sharing is off, but the server didn’t stop.");
            }
            Ok(())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        for watched in this.inbox.codex.values_mut() {
                            watched.joined = false;
                        }
                    }
                    Err(said) => {
                        let command = format!("codex {}", STOP.join(" "));
                        this.sidebar
                            .report(trf("{} Run: {}", &[tr(said), &command]));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn codex_command(&self) -> Option<(PathBuf, Vec<String>)> {
        let codex = AGENTS.iter().find(|agent| agent.id == "codex")?;
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))?;
        let own = self.agents.settings.get("codex");
        command_of(codex, own.and_then(|s| s.command.as_deref()), &search)
    }
}
