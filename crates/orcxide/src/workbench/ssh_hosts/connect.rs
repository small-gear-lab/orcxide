// Asking for passphrases and passwords, testing a connection, connecting and disconnecting a host and what is shown
// of it in the status bar follow Orca (https://github.com/stablyai/orca), commit 482c3f76:
//   src/renderer/src/components/ssh-authentication/SshPassphraseDialog.tsx
//   src/renderer/src/components/status-bar/host-connections/SshStatusSegment.tsx
//   src/renderer/src/components/settings/ssh/targets/SshTargetCard.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The connections to the hosts: what `ssh` asks, testing, connecting and disconnecting.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};

use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use super::{HostForm, Workbench, dim, dim_text};
use crate::askpass::Asked;
use crate::connections::{self, Keeping};
use crate::i18n::{tr, trf};
use crate::remotes::{Reach, clean};
use crate::ssh_target::SshTarget;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

/// How the connection of a host is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::workbench) enum Link {
    Disconnected,
    Connecting,
    Connected,
    Failed(String),
}

impl Link {
    const fn said(&self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting…",
            Self::Connected => "Connected",
            Self::Failed(_) => "Connection failed",
        }
    }
}

/// A question of `ssh` that the window shows.
struct Question {
    asked: Asked,
    input: Entity<InputState>,
    _events: Subscription,
}

#[cfg(test)]
impl Links {
    /// The question that is shown.
    pub(super) fn asking(&self) -> Option<&str> {
        let question = self.questions.front();
        question.map(|question| question.asked.prompt.as_str())
    }
}

/// What the window keeps of its connections.
#[derive(Default)]
pub(in crate::workbench) struct Links {
    pub(in crate::workbench) keeping: Option<Keeping>,
    pub(in crate::workbench) states: BTreeMap<String, Link>,
    questions: VecDeque<Question>,
    /// The attempts whose question was cancelled: what they ask next is not shown.
    declined: HashSet<u64>,
}

impl Workbench {
    /// Connect with `keeping`, show what `ssh` asks there, and connect what was connected the last time.
    pub fn set_ssh_connections(
        &mut self,
        keeping: Keeping,
        questions: async_channel::Receiver<Asked>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let before = connections::remembered(&keeping.remembered);
        self.hosts.links.keeping = Some(keeping);
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(asked) = questions.recv().await {
                let shown = this.update_in(cx, |this, window, cx| {
                    this.put_question(asked, window, cx);
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
        let listed = self.listed_hosts();
        for host in before {
            let stays_away = (self.hosts.targets.iter())
                .any(|target| target.label == host && !target.reconnects_on_launch());
            if listed.contains(&host) && !stays_away {
                self.connect_host(&host, window, cx);
            }
        }
    }

    /// How `ssh` reaches `host`, through the connection of the window when there is one.
    pub(in crate::workbench) fn reach(&self, host: &str) -> Reach {
        let mut reach = Reach::of(host, &self.hosts.targets);
        if let Some(keeping) = &self.hosts.links.keeping {
            reach
                .options
                .extend(connections::shared(&keeping.directory));
        }
        reach
    }

    fn shares_connection(&self, host: &str) -> bool {
        !(self.hosts.targets.iter())
            .any(|target| target.label == host && !target.reuses_connection())
    }

    /// The hosts that were added, and those of the projects.
    pub(in crate::workbench) fn listed_hosts(&self) -> Vec<String> {
        let added = self.hosts.targets.iter().map(|target| target.label.clone());
        let of_projects = self.remotes.iter().map(|remote| remote.host.clone());
        let mut hosts: Vec<String> = Vec::new();
        for host in added.chain(of_projects) {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        hosts
    }

    fn remember_link(&mut self, host: &str, connected: bool) {
        if let Some(keeping) = &self.hosts.links.keeping
            && let Err(error) = connections::remember(&keeping.remembered, host, connected)
        {
            self.sidebar.report(error.to_string());
        }
    }

    pub(in crate::workbench) fn connect_host(
        &mut self,
        host: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let attempt = self.next_id();
        let (Some(keeping), Some(ssh)) = (&self.hosts.links.keeping, self.ssh()) else {
            return;
        };
        let askpass = keeping.askpass.clone();
        let reach = self.reach(host);
        self.hosts
            .links
            .states
            .insert(host.to_owned(), Link::Connecting);
        cx.notify();
        let connecting = cx.background_spawn(async move {
            connections::connect(&reach, &ssh, Some(&askpass), attempt)
        });
        let host = host.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let done = connecting.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let link = match done {
                    Ok(()) => {
                        this.remember_link(&host, true);
                        // As Orca, which puts them in with each connection: what was installed since is found.
                        this.hosts.hooked.remove(&host);
                        this.read_hosts(window, cx);
                        Link::Connected
                    }
                    Err(why) => Link::Failed(why),
                };
                this.hosts.links.states.insert(host, link);
                cx.notify();
            });
        })
        .detach();
    }

    /// Disconnect `host`, after asking when terminals of it are open: they go through the connection.
    pub(in crate::workbench) fn ask_disconnect_host(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut open = self.tabs_on(host);
        for other in self.other_windows(cx) {
            open += other.workbench.read(cx).tabs_on(host);
        }
        // Terminals of a host that shares no connection stay.
        if open == 0 || !self.shares_connection(host) {
            self.disconnect_host(host, window, cx);
            return;
        }
        let lines = vec![
            Line::Text(host.to_owned()),
            Line::Warning(trf(
                "Terminals that will lose their connection: {}",
                &[&open.to_string()],
            )),
            Line::Warning(
                tr("Programs that are not kept by a relay on the host are stopped.").to_owned(),
            ),
        ];
        let host = host.to_owned();
        let go = Choice::new("disconnect", "Disconnect", true, move |this, window, cx| {
            this.disconnect_host(&host, window, cx);
        });
        let ticket = self.next_id();
        self.hosts.form = None;
        let title = tr("Disconnect").to_owned();
        let asked = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn tabs_on(&self, host: &str) -> usize {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter(|tab| tab.host.as_ref().is_some_and(|place| place.host == host))
            .count()
    }

    fn disconnect_host(&mut self, host: &str, window: &Window, cx: &mut Context<Self>) {
        if !self.shares_connection(host) {
            self.remember_link(host, false);
            let states = &mut self.hosts.links.states;
            states.insert(host.to_owned(), Link::Disconnected);
            cx.notify();
            return;
        }
        let Some(ssh) = self.ssh() else {
            return;
        };
        let reach = self.reach(host);
        self.remember_link(host, false);
        let closing = cx.background_spawn(async move { connections::disconnect(&reach, &ssh) });
        let host = host.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let done = closing.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(why) = done {
                    this.sidebar
                        .report(format!("{}: {why}", tr("Disconnect failed")));
                } else {
                    this.hosts.links.states.insert(host, Link::Disconnected);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask which hosts are connected, as their terminals connect them too.
    pub(in crate::workbench) fn check_connections(&self, window: &Window, cx: &Context<Self>) {
        let Some(ssh) = self.ssh().filter(|_| self.hosts.links.keeping.is_some()) else {
            return;
        };
        let hosts: Vec<(String, Reach)> = self
            .listed_hosts()
            .into_iter()
            // Without a shared connection there is none to ask about.
            .filter(|host| self.shares_connection(host))
            .map(|host| {
                let reach = self.reach(&host);
                (host, reach)
            })
            .collect();
        if hosts.is_empty() {
            return;
        }
        let asked = cx.background_spawn(async move {
            hosts
                .into_iter()
                .map(|(host, reach)| (host, connections::connected(&reach, &ssh)))
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asked.await;
            let _ = this.update(cx, |this, cx| {
                for (host, connected) in found {
                    let states = &mut this.hosts.links.states;
                    let before = states.get(&host);
                    // What is being made, and why it failed, stay as they are told.
                    if matches!(before, Some(Link::Connecting))
                        || (!connected && matches!(before, Some(Link::Failed(_))))
                    {
                        continue;
                    }
                    let link = if connected {
                        Link::Connected
                    } else {
                        Link::Disconnected
                    };
                    if before != Some(&link) {
                        if connected && before.is_some() {
                            this.hosts.hooked.remove(&host);
                        }
                        states.insert(host, link);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Log in once with what the form of a host describes.
    pub(super) fn test_host(
        &mut self,
        target: Result<SshTarget, String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let attempt = self.next_id();
        let ssh = self.ssh();
        let askpass = (self.hosts.links.keeping.as_ref()).map(|keeping| keeping.askpass.clone());
        let Some(HostForm::Host { tested, .. }) = &mut self.hosts.form else {
            return;
        };
        let target = match target {
            Ok(target) => target,
            Err(why) => {
                *tested = Some((attempt, Some(Err(why))));
                cx.notify();
                return;
            }
        };
        *tested = Some((attempt, None));
        cx.notify();
        let testing = cx.background_spawn(async move {
            let ssh = ssh.ok_or_else(|| tr("ssh is not installed").to_owned())?;
            let reach = Reach::of(&target.label, std::slice::from_ref(&target));
            connections::test(&reach, &ssh, askpass.as_ref(), attempt)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = testing.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(HostForm::Host {
                    tested: Some((of, result)),
                    ..
                }) = &mut this.hosts.form
                    && *of == attempt
                {
                    *result = Some(done);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What is said of a test in the form of a host.
    pub(super) fn tested_line(
        tested: Option<&(u64, Option<Result<(), String>>)>,
        cx: &App,
    ) -> Option<Div> {
        Some(match &tested?.1 {
            None => dim(tr("Testing…"), cx),
            Some(Ok(())) => div()
                .text_color(cx.theme().success)
                .child(tr("Connection successful")),
            Some(Err(why)) => div().text_color(cx.theme().danger).child(clean(why)),
        })
    }

    /// Show what `ssh` asks.
    fn put_question(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        if self.hosts.links.declined.contains(&asked.attempt) {
            asked.answer(None);
            return;
        }
        // A question to agree to shows what is typed; a secret does not.
        let secret = !asked.prompt.contains("(yes/no");
        let input = cx.new(|cx| InputState::new(window, cx).masked(secret));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.answer_question(true, window, cx);
            }
        });
        self.hosts.links.questions.push_back(Question {
            asked,
            input,
            _events: events,
        });
        self.focus_question(window, cx);
        cx.notify();
    }

    /// Give the keys to the question of `ssh`, when there is one.
    pub(in crate::workbench) fn focus_question(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(question) = self.hosts.links.questions.front() else {
            return false;
        };
        let input = question.input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        true
    }

    fn answer_question(&mut self, give: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = self.hosts.links.questions.pop_front() else {
            return;
        };
        let typed = question.input.read(cx).value().to_string();
        // Nothing of it stays in the field.
        question.input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        if !give {
            self.hosts.links.declined.insert(question.asked.attempt);
        }
        question.asked.answer(give.then_some(typed));
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The title of the dialog of a question of `ssh`, and its content.
    pub(in crate::workbench) fn question_of_ssh(
        &self,
        cx: &Context<Self>,
    ) -> Option<(&'static str, AnyElement)> {
        let question = self.hosts.links.questions.front()?;
        let prompt = question.asked.prompt.to_lowercase();
        let (title, label) = if prompt.contains("passphrase") {
            (tr("SSH Key Passphrase"), tr("Unlock"))
        } else if prompt.contains("password") {
            (tr("SSH Password"), tr("Connect"))
        } else {
            (tr("SSH Verification"), tr("Continue"))
        };
        let cancel = button("askpass-cancel", tr("Cancel"), false, cx)
            .debug_selector(|| "askpass-cancel".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.answer_question(false, window, cx);
            }));
        let confirm = button("askpass-answer", label, true, cx)
            .debug_selector(|| "askpass-answer".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.answer_question(true, window, cx);
            }));
        let asked = question
            .asked
            .prompt
            .lines()
            .map(|line| dim_text(clean(line), cx));
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.answer_question(false, window, cx);
                }
            }))
            .children(asked)
            .child(Input::new(&question.input))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(confirm),
            );
        Some((title, content.into_any_element()))
    }

    /// How many hosts are connected, in the status bar; nothing without hosts.
    pub(in crate::workbench) fn hosts_segment(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let hosts = self.listed_hosts();
        if self.hosts.links.keeping.is_none() || hosts.is_empty() {
            return None;
        }
        let states = &self.hosts.links.states;
        let connected = hosts
            .iter()
            .filter(|host| states.get(*host) == Some(&Link::Connected))
            .count();
        let said = trf("Remote Hosts: {} connected", &[&connected.to_string()]);
        Some(
            div()
                .id("status-hosts")
                .debug_selector(|| "status-hosts".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .child(Icon::new(IconName::Server).size_3())
                .child(format!("{connected}/{}", hosts.len()))
                .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.show_connections(window, cx))),
        )
    }

    pub(in crate::workbench) fn show_connections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts.form = Some(HostForm::Connections {
            focus: cx.focus_handle(),
            picked: BTreeSet::new(),
            anchor: None,
        });
        self.focus_host_form(window, cx);
        self.check_connections(window, cx);
        cx.notify();
    }

    /// The content of the dialog of the connections.
    pub(super) fn connections_view(
        &self,
        focus: &FocusHandle,
        picked: &BTreeSet<String>,
        cx: &Context<Self>,
    ) -> (&'static str, AnyElement) {
        let muted = cx.theme().muted_foreground;
        let rows = self
            .listed_hosts()
            .into_iter()
            .enumerate()
            .map(|(at, host)| {
                let link = self.hosts.links.states.get(&host).cloned();
                let link = link.unwrap_or(Link::Disconnected);
                let connected = link == Link::Connected;
                let act = (link != Link::Connecting).then(|| {
                    let host = host.clone();
                    let label = if connected {
                        tr("Disconnect")
                    } else {
                        tr("Connect")
                    };
                    button(("link", at), label, false, cx)
                        .debug_selector(move || format!("link-{at}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if connected {
                                this.ask_disconnect_host(&host, window, cx);
                            } else {
                                this.connect_host(&host, window, cx);
                            }
                        }))
                });
                let why = match &link {
                    Link::Failed(why) => Some(why.clone()),
                    _ => None,
                };
                // A host that only a project names was not added, so there is nothing to remove of it.
                let added = self.hosts.targets.iter().any(|t| t.label == host);
                let pick = added.then(|| {
                    let of = host.clone();
                    let tick = Checkbox::new(("pick-host", at))
                        .checked(picked.contains(&host))
                        .on_click(cx.listener(move |this, _: &bool, window, cx| {
                            this.pick_host(&of, window.modifiers().shift, cx);
                        }));
                    div()
                        .debug_selector(move || format!("pick-host-{at}"))
                        .child(tick)
                });
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(pick)
                            .child(div().flex_1().min_w_0().truncate().child(host))
                            .child(div().text_color(muted).child(tr(link.said())))
                            .children(act),
                    )
                    .children(
                        why.map(|why| div().text_xs().text_color(cx.theme().danger).child(why)),
                    )
            });
        let close = button("cancel", tr("Close"), false, cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_host_form(window, cx)));
        let content = div()
            .track_focus(focus)
            .flex()
            .flex_col()
            .gap_2()
            .min_h_0()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_host_form(window, cx);
                }
            }))
            .child(
                div()
                    .id("connections")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h_96()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(self.picked_hosts_bar(cx))
            .child(div().flex().justify_end().child(close));
        (tr("Remote Hosts"), content.into_any_element())
    }

    /// The state of the connection of a host, for tests.
    #[cfg(test)]
    pub(super) fn link_of(&self, host: &str) -> Option<Link> {
        self.hosts.links.states.get(host).cloned()
    }
}
