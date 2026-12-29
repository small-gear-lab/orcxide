// The bars over a terminal service that needs a restart, the table of its sessions, the questions and their wording
// follow Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/maintenance/terminal-daemon/UnkeptTerminalsBanner.tsx
//   src/renderer/src/components/maintenance/terminal-daemon/StalledTerminalDaemonBanner.tsx
//   src/renderer/src/components/maintenance/terminal-daemon/TerminalDaemonBannerFrame.tsx
//   src/renderer/src/components/settings/terminal/session-management/ManageSessionsSection.tsx
//   src/renderer/src/components/settings/terminal/session-management/ManageSessionsTable.tsx
//   src/renderer/src/components/settings/terminal/session-management/ManageSessionsRow.tsx
//   src/renderer/src/components/settings/terminal/session-management/ManageSessionKillDialog.tsx
//   src/renderer/src/components/shared/useDaemonActions.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The daemon as the window shows it: the sessions it runs, the bar over one that is older or stuck, and its restart.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_protocol::{SessionId, SessionInfo};
use orcxide_terminal::{Running, running};

use super::confirm::{Choice, Confirmation, Line, listed};
use super::dialog::button;
use super::ports::action;
use super::{Overlay, Workbench};
use crate::backend::{Backend, Client};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::saved::SavedTab;
use crate::service::Service;

/// How often the daemon is asked whether it still answers, as Orca asks its own.
const HEALTH_EVERY: Duration = Duration::from_secs(30);
/// How long it may take over that before it is taken for stuck.
const HEALTHY_WITHIN: Duration = Duration::from_secs(10);

/// "Dismiss" holds for this run of the program, in every window.
#[derive(Default)]
struct Dismissed(bool);

impl Global for Dismissed {}

#[derive(Default)]
pub(super) struct DaemonCare {
    /// The daemon of this computer; none in a window of a test, which must not reach the one of who runs it.
    pub(super) service: Option<Service>,
    stalled: bool,
    /// A restart is under way.
    restarting: bool,
    /// How the last restart ended.
    said: Option<&'static str>,
}

/// What a window brings back after a restart.
struct Before {
    /// The tabs that had a terminal of the daemon, by their numbers here, as the layout keeps them.
    tabs: Vec<(Id, Option<PathBuf>, SavedTab)>,
    /// The terminals of the floating panel, by their panes.
    floating: Vec<(Id, SessionId)>,
    /// The window ran its terminals itself, so what the daemon keeps was not brought back yet.
    degraded: bool,
}

/// A row of the table of sessions.
struct Row {
    /// What the daemon calls it; a terminal that the window runs itself has no such number.
    session: Option<SessionId>,
    pane: Option<Id>,
    place: Option<PathBuf>,
}

/// The last two parts of a directory.
fn short(place: Option<&Path>) -> String {
    let Some(place) = place else {
        return tr("unknown").to_owned();
    };
    let parts: Vec<_> = place
        .iter()
        .filter(|part| *part != "/")
        .map(|part| part.to_string_lossy())
        .collect();
    if parts.len() > 2 {
        parts[parts.len() - 2..].join("/")
    } else {
        place.display().to_string()
    }
}

/// What a session is called in the question of a restart.
pub(super) fn named(session: &SessionInfo) -> String {
    let title = session.title.as_ref().filter(|title| !title.is_empty());
    let place = short(session.working_directory.as_deref());
    let name = title.map_or_else(|| place.clone(), |title| format!("{title} — {place}"));
    match session.process.map(running) {
        Some(Running::Program(program)) => format!("{name} ({program})"),
        _ => name,
    }
}

impl Workbench {
    /// Give the window the daemon it may restart, and have it watched.
    pub fn set_daemon_service(&mut self, service: Option<Service>, cx: &Context<Self>) {
        let watched = self.sidebar.daemon.service.is_some();
        self.sidebar.daemon.service = service;
        if !watched && self.sidebar.daemon.service.is_some() {
            Self::watch_daemon(cx);
        }
    }

    pub(super) fn daemon_client(&self) -> Option<std::sync::Arc<Client>> {
        match &self.backend {
            Backend::Daemon(client) => Some(client.clone()),
            Backend::Local(_) => None,
        }
    }

    /// Ask the daemon now and then whether it still answers.
    fn watch_daemon(cx: &Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(HEALTH_EVERY).await;
                let Ok(client) = this.update(cx, |this, _| this.daemon_client()) else {
                    break;
                };
                let Some(client) = client else {
                    continue;
                };
                let stalled = cx
                    .background_spawn(async move { client.stalled(HEALTHY_WITHIN) })
                    .await;
                // Loss of contact does not prove that it is stuck.
                if let Some(stalled) = stalled {
                    let kept = this.update(cx, |this, cx| this.set_stalled(stalled, cx));
                    if kept.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn set_stalled(&mut self, stalled: bool, cx: &mut Context<Self>) {
        if self.sidebar.daemon.stalled != stalled {
            self.sidebar.daemon.stalled = stalled;
            cx.notify();
        }
    }

    pub(super) const fn daemon_stalled(&self) -> bool {
        self.sidebar.daemon.stalled
    }

    /// The window runs its terminals itself although there is a daemon to have: an older one, or one that failed.
    fn unkept(&self, cx: &App) -> bool {
        matches!(self.backend, Backend::Local(_))
            && self.sidebar.daemon.service.is_some()
            && !cx.try_global::<Dismissed>().is_some_and(|d| d.0)
    }

    /// The bar over the sidebar about the daemon, and what the last restart came to.
    pub(super) fn daemon_banners(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let frame = |id: &'static str, title: &'static str, body: &'static str, actions: Div| {
            div()
                .debug_selector(move || id.to_owned())
                .flex()
                .flex_none()
                .gap_2()
                .mx_2()
                .mb_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().danger.opacity(0.5))
                .text_xs()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size_3p5()
                        .flex_none()
                        .text_color(cx.theme().danger),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().font_weight(FontWeight::BOLD).child(tr(title)))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr(body)),
                        )
                        .child(actions),
                )
                .into_any_element()
        };
        let row = || div().flex().flex_wrap().gap_1();
        let mut banners = Vec::new();
        if self.sidebar.daemon.stalled {
            let review = button("daemon-review", tr("Review restart options"), false, cx)
                .debug_selector(|| "daemon-review".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.show_sessions(window, cx)));
            banners.push(frame(
                "daemon-stalled",
                "Terminal service may need a restart",
                "Background work on this computer is stalled. Typing and new terminals may not work. Restarting the terminal service ends its running terminals and commands.",
                row().child(review),
            ));
        }
        if self.unkept(cx) {
            let restart = button("daemon-restart", tr("Restart service"), false, cx)
                .debug_selector(|| "daemon-restart".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.ask_restart_daemon(window, cx)));
            let dismiss = button("daemon-dismiss", tr("Dismiss"), false, cx)
                .debug_selector(|| "daemon-dismiss".to_owned())
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.default_global::<Dismissed>().0 = true;
                    cx.refresh_windows();
                }));
            banners.push(frame(
                "daemon-unkept",
                "New terminals end when orcxide quits",
                "The terminal service on this computer can’t keep them running. Restart it to fix this. Restarting also ends your open terminals and agents.",
                row().child(restart).child(dismiss),
            ));
        }
        if let Some(said) = self.sidebar.daemon.said {
            banners.push(
                div()
                    .id("daemon-said")
                    .debug_selector(|| "daemon-said".to_owned())
                    .flex_none()
                    .mx_2()
                    .mb_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .cursor_pointer()
                    .child(tr(said))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar.daemon.said = None;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        banners
    }

    /// What is good news goes by itself, as Orca's toast does.
    fn unsay_restarted(cx: &Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(4))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar.daemon.said == Some("Daemon restarted.") {
                    this.sidebar.daemon.said = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The settings, at the row where the sessions are listed.
    fn show_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_at(super::settings::Section::Terminal, window, cx);
        self.seek_setting(tr("Manage sessions"), window, cx);
    }

    /// Ask before the daemon is restarted, naming every terminal that ends with it.
    pub(super) fn ask_restart_daemon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(service) = self.sidebar.daemon.service.clone() else {
            return;
        };
        if self.sidebar.daemon.restarting {
            return;
        }
        let said = tr(
            "Restarting ends everything running in your open terminals, including agents. Unsaved work will be lost. Terminals on remote hosts are not affected.",
        );
        let title = tr("Restart the terminal service?").to_owned();
        let ticket = self.next_id();
        let mut asked = Confirmation::new(
            title,
            vec![Line::Text(said.to_owned())],
            Vec::new(),
            ticket,
            cx,
        );
        // Until it is known what would be lost, only to cancel can be chosen.
        asked.waiting = true;
        self.ask_confirmation(asked, window, cx);
        let reading = cx.background_spawn(async move { service.terminals() });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                // A daemon that is stuck says nothing: the tabs of the windows are what is known.
                let mut known = Vec::new();
                if found.is_err() {
                    known = this.tab_names(cx);
                    for other in this.other_windows(cx) {
                        known.extend(other.workbench.read(cx).tab_names(cx));
                    }
                }
                let Some(asked) = this.confirmation.as_mut().filter(|c| c.ticket == ticket) else {
                    return;
                };
                let mut lines = vec![Line::Text(said.to_owned())];
                if let Ok(sessions) = found {
                    let names: Vec<String> = sessions.iter().map(named).collect();
                    lines.extend(listed("Terminals that will be ended: {}", &names));
                } else {
                    let untold = tr("What runs in a terminal cannot be told.");
                    lines.push(Line::Warning(untold.to_owned()));
                    lines.extend(listed("Terminals that will be ended: {}", &known));
                }
                let restart = Choice::new("restart-daemon", "Restart", true, |this, window, cx| {
                    this.restart_daemon(window, cx);
                });
                asked.answerable(lines, vec![restart]);
                cx.notify();
            });
        })
        .detach();
    }

    fn tab_names(&self, cx: &App) -> Vec<String> {
        let tabs = self
            .workspaces
            .iter()
            .flat_map(|w| w.tabs.iter().enumerate());
        tabs.map(|(at, tab)| self.tab_title(tab, at, cx)).collect()
    }

    /// End the daemon, start another, and bring the tabs of every window back in it. As agreed to.
    fn restart_daemon(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(service) = self.sidebar.daemon.service.clone() else {
            return;
        };
        self.sidebar.daemon.restarting = true;
        self.sidebar.daemon.said = Some("Restarting…");
        cx.notify();
        let this_window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Some(this) = this.upgrade() else {
                return;
            };
            // Not from within the update of this window, so that the others can be reached as well.
            let windows = cx.update(|cx| {
                let others = this.read(cx).other_windows(cx);
                let mut windows = vec![(this.clone(), this_window)];
                windows.extend(others.into_iter().map(|o| (o.workbench, o.window)));
                windows
            });
            let mut before = Vec::new();
            for (workbench, window) in &windows {
                let kept = window.update(cx, |_, _, cx| {
                    workbench.update(cx, |this, cx| this.before_restart(cx))
                });
                before.extend(kept.ok().map(|kept| (workbench.clone(), *window, kept)));
            }
            let restarted = cx
                .background_spawn(async move {
                    service.stop()?;
                    service.connect()
                })
                .await;
            let client = restarted.map(std::sync::Arc::new);
            for (workbench, window, kept) in before {
                let client = client.clone();
                let _ = window.update(cx, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.after_restart(client, kept, window, cx));
                });
            }
        })
        .detach();
    }

    /// Note what is in the terminals of the daemon, and stop hearing them: their end must not close their tabs.
    fn before_restart(&self, cx: &mut Context<Self>) -> Before {
        let mut tabs = Vec::new();
        for workspace in &self.workspaces {
            for tab in &workspace.tabs {
                if let Some(saved) = self.saved_tab(tab, &mut 0) {
                    tabs.push((tab.id, workspace.path.clone(), saved));
                }
            }
        }
        let floating = self
            .floating_panes()
            .iter()
            .filter_map(|&pane| Some((pane, self.panes.get(&pane)?.session?)))
            .collect();
        for pane in self.panes.values().filter(|pane| pane.session.is_some()) {
            pane.view.update(cx, |view, _| view.detach());
        }
        Before {
            tabs,
            floating,
            degraded: matches!(self.backend, Backend::Local(_)),
        }
    }

    fn after_restart(
        &mut self,
        client: Result<std::sync::Arc<Client>, String>,
        before: Before,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.daemon.restarting = false;
        self.sidebar.daemon.stalled = false;
        match client {
            Ok(client) => {
                self.backend = Backend::Daemon(client);
                self.sidebar.daemon.said = Some("Daemon restarted.");
                Self::unsay_restarted(cx);
            }
            Err(error) => {
                eprintln!("orcxide: the daemon could not be restarted: {error}");
                self.sidebar.daemon.said = Some("Couldn’t restart the terminal service.");
            }
        }
        if before.degraded {
            self.take_up_kept(window, cx);
        }
        for (id, path, saved) in before.tabs {
            self.bring_back_tab(id, path.as_deref(), &saved, window, cx);
        }
        for (pane, session) in before.floating {
            self.bring_back_floating(pane, session, window, cx);
        }
        self.focus_active(window, cx);
        self.read_terminals(window, cx);
        cx.notify();
    }

    /// One row for each session of the daemon; without one, for each terminal of this window.
    fn session_rows(&self) -> Option<Vec<Row>> {
        if self.daemon_client().is_none() {
            let mut panes: Vec<Id> = self.panes.keys().copied().collect();
            panes.sort_unstable();
            let rows = panes.into_iter().map(|pane| Row {
                session: None,
                pane: Some(pane),
                place: None,
            });
            return Some(rows.collect());
        }
        let sessions = self.usage.resources.sessions.as_ref()?;
        Some(
            sessions
                .iter()
                .map(|session| Row {
                    session: Some(session.session),
                    pane: self
                        .panes
                        .iter()
                        .find(|(_, pane)| pane.session == Some(session.session))
                        .map(|(id, _)| *id),
                    place: session.working_directory.clone(),
                })
                .collect(),
        )
    }

    /// Ask before one session is ended.
    fn ask_kill_session(
        &mut self,
        session: Option<SessionId>,
        pane: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = session.map_or_else(
            || self.pane_name(pane, cx),
            |session| format!("term_{session}"),
        );
        let lines = vec![Line::Warning(trf(
            "Force-quits {}. Any unsaved work in that pane is lost. This can't be undone.",
            &[&name],
        ))];
        let kill = Choice::new(
            "kill-session",
            "Kill session",
            true,
            move |this, window, cx| {
                this.kill_session(session, pane, window, cx);
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(
            tr("Kill this session?").to_owned(),
            lines,
            vec![kill],
            ticket,
            cx,
        );
        self.ask_confirmation(asked, window, cx);
    }

    fn pane_name(&self, pane: Option<Id>, cx: &App) -> String {
        let pane = pane.and_then(|pane| self.panes.get(&pane));
        pane.map_or_else(String::new, |pane| pane.view.read(cx).title().to_owned())
    }

    fn kill_session(
        &mut self,
        session: Option<SessionId>,
        pane: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = pane {
            self.end_terminals(&[pane], Vec::new(), window, cx);
        } else if let (Some(session), Some(client)) = (session, self.daemon_client()) {
            client.close(session);
        }
        if let (Some(session), Some(sessions)) = (session, &mut self.usage.resources.sessions) {
            sessions.retain(|s| s.session != session);
        }
        self.read_terminals(window, cx);
        cx.notify();
    }

    /// The table of the sessions in the settings.
    pub(super) fn sessions_control(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = self.session_rows();
        let count = rows.as_ref().map(Vec::len);
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(count.map_or_else(
                        || tr("Sessions").to_owned(),
                        |count| trf("Sessions ({})", &[&count.to_string()]),
                    )),
            )
            .child(
                action(
                    ("sessions-refresh", 0),
                    IconName::RefreshCw,
                    tr("Refresh").to_owned(),
                )
                .debug_selector(|| "sessions-refresh".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.read_terminals(window, cx))),
            )
            .child(div().flex_1())
            .child(
                button("sessions-end-all", tr("Kill all sessions"), false, cx)
                    .debug_selector(|| "sessions-end-all".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_end_all(window, cx))),
            )
            .when(self.sidebar.daemon.service.is_some(), |heading| {
                let label = if self.sidebar.daemon.restarting {
                    tr("Restarting…")
                } else {
                    tr("Restart daemon")
                };
                heading.child(
                    button("sessions-restart", label, false, cx)
                        .debug_selector(|| "sessions-restart".to_owned())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.ask_restart_daemon(window, cx)),
                        ),
                )
            });
        let empty = |said: &'static str| div().px_3().py_4().text_color(muted).child(tr(said));
        let body = match rows {
            None => empty("Loading…").into_any_element(),
            Some(rows) if rows.is_empty() => empty("No sessions.").into_any_element(),
            Some(rows) => div()
                .id("sessions-rows")
                .flex()
                .flex_col()
                .max_h(px(204.))
                .overflow_y_scroll()
                .children(
                    rows.into_iter()
                        .enumerate()
                        .map(|(at, row)| self.session_row(at, row, cx)),
                )
                .into_any_element(),
        };
        let degraded = (matches!(self.backend, Backend::Local(_))
            && self.sidebar.daemon.service.is_some())
        .then(|| {
            div()
                .debug_selector(|| "sessions-degraded".to_owned())
                .text_color(cx.theme().warning)
                .child(tr(
                    "New local shells will end when you quit orcxide. Restart the daemon to restore persistent terminals.",
                ))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_96()
            .text_xs()
            .children(degraded)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(heading)
                    .child(body),
            )
    }

    fn session_row(&self, at: usize, row: Row, cx: &Context<Self>) -> AnyElement {
        let Row {
            session,
            pane,
            place,
        } = row;
        let place = place.or_else(|| {
            let pane = pane.and_then(|pane| self.panes.get(&pane))?;
            pane.view.read(cx).working_directory()
        });
        let id = session.map_or_else(String::new, |session| format!("term_{session}"));
        let name = session.map_or_else(|| self.pane_name(pane, cx), |_| id.clone());
        let kill = action(
            ("session-kill", at),
            IconName::Close,
            trf("Kill session {}", &[&name]),
        )
        .debug_selector(move || format!("session-kill-{at}"))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.ask_kill_session(session, pane, window, cx);
        }));
        div()
            .id(("session-row", at))
            .debug_selector(move || format!("session-row-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(
                div()
                    .flex_none()
                    .size_1p5()
                    .rounded_full()
                    .bg(cx.theme().success),
            )
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(short(place.as_deref())),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(id))
            .child(kill)
            .when_some(pane, |row, pane| {
                row.cursor_pointer()
                    .hover(|row| row.bg(cx.theme().sidebar_accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.overlay == Some(Overlay::Settings) {
                            this.toggle_settings(window, cx);
                        }
                        this.go_to_terminal(pane, window, cx);
                    }))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, short};

    #[test]
    fn a_directory_is_named_by_its_last_two_parts() {
        assert_eq!(short(Some(Path::new("/home/u/work/repo"))), "work/repo");
        assert_eq!(short(Some(Path::new("/tmp/x"))), "/tmp/x");
        assert_eq!(short(None), "unknown");
    }
}
