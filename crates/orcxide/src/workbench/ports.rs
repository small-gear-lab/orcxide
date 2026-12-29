// The lists of ports, their actions and their wording follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/components/status-bar/host-connections/PortsStatusSegment.tsx
//   src/renderer/src/components/status-bar/host-connections/ports-status-popover-rows.tsx
//   src/renderer/src/components/right-sidebar/ports/local-port-row.tsx
//   src/renderer/src/components/right-sidebar/ports/local-workspace-ports-panel.tsx
//   src/renderer/src/lib/workspace-ports/workspace-port-urls.ts
// The label of a localhost link also follows it, at commit 7873f6ff7468:
//   src/renderer/src/lib/browser/navigation/http-link-localhost-route.ts
// The plug of a card of a workspace follows it, at commit ac959917b:
//   src/renderer/src/components/sidebar/workspace-card/details/WorktreeCardPorts.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The ports that are listened on: the card over the status bar and the panel of the right sidebar, to open one,
//! copy its address or stop what listens there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{LabelProxy, Listener, Refused, label_of, stop_listener};

use super::Workbench;
use super::listing::Entry;

use super::sidebar::small;
use crate::i18n::{tr, trf};

/// Ports of a host or of this machine that are served over TLS.
const HTTPS_PORTS: [u16; 2] = [443, 8443];

/// A stopped server may be seen for a moment still.
const SETTLE: Duration = Duration::from_millis(500);

/// What is shown of the ports.
#[derive(Default)]
pub(super) struct Ports {
    /// The card over the status bar is shown.
    card: bool,
    /// The ports of no workspace are listed.
    external: bool,
    /// Why the last stop did not happen.
    said: Option<String>,
    pub(super) ssh: super::forwards::Forwards,
    /// The proxy of the labelled localhost addresses.
    labels: LabelProxy,
}

pub(super) fn url_of(address: &str, port: u16) -> String {
    let scheme = if HTTPS_PORTS.contains(&port) {
        "https"
    } else {
        "http"
    };
    format!("{scheme}://{address}")
}

/// A small button of a row, which says on hover what it does.
pub(super) fn action(id: (&'static str, usize), icon: IconName, label: String) -> Stateful<Div> {
    let (name, at) = id;
    small(id, icon)
        .debug_selector(move || format!("{name}-{at}"))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
}

/// The heading of a list, with how many it has.
pub(super) fn heading(title: String, count: usize, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .pt_2()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(div().truncate().child(title))
        .child(count.to_string())
}

impl Workbench {
    /// The workspaces that listen on a port, by their name, with the one that is shown first.
    fn port_groups(&self) -> Vec<(PathBuf, String, Vec<Listener>)> {
        let here = self.workspace().path.clone();
        let mut groups: Vec<_> = self
            .usage
            .workspaces_with_ports()
            .map(|(path, listeners)| (path.clone(), self.workspace_name(path), listeners.to_vec()))
            .collect();
        groups.sort_by_key(|(path, name, _)| (Some(path) != here.as_ref(), name.clone()));
        groups
    }

    pub(super) fn toggle_ports_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.ports.card = !self.usage.ports.card;
        self.usage.ports.said = None;
        if self.usage.ports.card {
            self.usage_focus.focus(window, cx);
            Self::scan_ports_now(window, cx);
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    fn close_ports_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.ports.card = false;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Read the processes now, and not at the next turn.
    pub(super) fn scan_ports_now(window: &Window, cx: &Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let _ = Self::read_usage(&this, cx).await;
        })
        .detach();
    }

    fn open_port(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.ports.card = false;
        // It listens on this computer: a browser that goes through a host would ask the host for it.
        if self.browser_spot().routed {
            return cx.open_url(&url);
        }
        let url = self.labelled_link(url);
        self.open_in_browser(url, window, cx);
    }

    /// Open a port of `host` that is forwarded to `here`: in a browser that goes through that host, at the host.
    pub(super) fn open_forwarded(
        &mut self,
        host: &str,
        on_host: &str,
        here: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spot = self.browser_spot();
        match spot.host.as_deref().filter(|_| spot.routed) {
            Some(through) if through == host => {
                self.open_in_browser(on_host.to_owned(), window, cx);
            }
            // Through another host, this computer's port is not there.
            Some(_) => cx.open_url(&here),
            None => self.open_in_browser(here, window, cx),
        }
    }

    fn go_to_port_owner(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.ports.card = false;
        self.show_workspace(Some(path), window, cx);
        cx.notify();
    }

    fn stop_port(
        &mut self,
        workspace: &Path,
        pid: u32,
        port: u16,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let stopped = stop_listener(&self.listed_paths(), workspace, pid, port);
        self.usage.ports.said = stopped.err().map(|refused| match refused {
            Refused::Gone => tr("The port is no longer listening.").to_owned(),
            Refused::NotOwned => {
                tr("Workspace ownership changed. Rescan before stopping the process.").to_owned()
            }
            Refused::Failed(why) => why,
        });
        if let Some(why) = &self.usage.ports.said {
            self.sidebar.report(why.clone());
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = Self::read_usage(&this, cx).await;
        })
        .detach();
        cx.notify();
    }

    /// One port: its number, what listens, where, and what can be done. Only a port of a workspace is stopped.
    fn port_row(
        at: usize,
        workspace: Option<&PathBuf>,
        listener: &Listener,
        cx: &Context<Self>,
    ) -> Div {
        let address = listener.address();
        let process = match (&listener.process, listener.pid) {
            (name, _) if !name.is_empty() => name.clone(),
            (_, Some(pid)) => format!("PID {pid}"),
            _ => tr("Unknown process").to_owned(),
        };
        let url = url_of(&address, listener.port);
        let copied = address.clone();
        let open = action(
            ("port-open", at),
            IconName::ExternalLink,
            tr("Open in Browser").to_owned(),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.open_port(url.clone(), window, cx)));
        let copy = action(
            ("port-copy", at),
            IconName::Copy,
            trf("Copy {}", &[&address]),
        )
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())));
        let stop = workspace
            .filter(|_| listener.pid.is_some())
            .map(|workspace| {
                let (workspace, listener) = (workspace.clone(), listener.clone());
                action(
                    ("port-stop", at),
                    IconName::Trash,
                    tr("Stop Process").to_owned(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(pid) = listener.pid {
                        this.stop_port(&workspace, pid, listener.port, window, cx);
                    }
                }))
            });
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .w_12()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(listener.port.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(process))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(address),
                    ),
            )
            .child(open)
            .child(copy)
            .children(stop)
    }

    /// The plug on a card of a workspace with ports. Under the pointer it lists them, with what can be done.
    pub(super) fn port_mark(
        &self,
        entry: Entry,
        path: &PathBuf,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let count = self.usage.listeners_of(path).len();
        if count == 0 {
            return None;
        }
        let id = entry.project * 1000 + entry.place;
        let (workbench, path) = (cx.weak_entity(), path.clone());
        let mark = div()
            .id(("port-mark", id))
            .debug_selector(move || format!("port-mark-{}-{}", entry.project, entry.place))
            .flex()
            .text_color(cx.theme().muted_foreground)
            // A press on it does not choose the workspace.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(Icon::new(IconName::Plug).size_3p5());
        let card = HoverCard::new(("port-card", id))
            .trigger(mark)
            .content(move |_, _, cx| {
                let rows = workbench.upgrade().map(|this| {
                    this.update(cx, |this, cx| {
                        let listeners = this.usage.listeners_of(&path);
                        div()
                            .flex()
                            .flex_col()
                            .w(px(320.))
                            .text_sm()
                            .child(heading(tr("Live ports").to_owned(), listeners.len(), cx))
                            .children(listeners.iter().enumerate().map(|(at, listener)| {
                                Self::port_row(at, Some(&path), listener, cx)
                            }))
                    })
                });
                div().children(rows)
            });
        Some(card.into_any_element())
    }

    /// Whether localhost links are opened under the name of their worktree.
    pub(super) const fn set_localhost_labels(&mut self, wanted: bool) {
        self.usage.ports.labels.wanted = wanted;
    }

    /// `url`, under the name of the workspace that listens on its port, where that is wanted.
    pub(super) fn labelled_link(&mut self, url: String) -> String {
        // The addresses of a host are not those of this computer, whatever listens here on the same port.
        let on_host = self.tab().is_some_and(|tab| tab.host.is_some());
        if !self.usage.ports.labels.wanted || on_host {
            return url;
        }
        let port = url::Url::parse(&url).ok().and_then(|url| url.port());
        let owner = port.and_then(|port| {
            let mut groups = self.usage.workspaces_with_ports();
            let found = groups.find(|(_, listening)| listening.iter().any(|l| l.port == port));
            found.map(|(path, _)| path.clone())
        });
        let Some(path) = owner else {
            return url;
        };
        let repository = self.sidebar.repository_holding(&path);
        let project = repository.as_deref().unwrap_or(&path).file_name();
        let project = project.map_or_default(|name| name.to_string_lossy().into_owned());
        let directory = path.to_string_lossy().into_owned();
        let name = self.workspace_name(&path);
        let wanted = label_of(&project, &name, &directory);
        let labelled = self.usage.ports.labels.labelled(&url, &wanted, &directory);
        labelled.unwrap_or(url)
    }

    /// The ports by workspace, and those of none, which are folded away at the start.
    pub(super) fn port_lists(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let mut at = 0;
        let groups = self.port_groups();
        if groups.is_empty() {
            rows.push(
                div()
                    .px_2()
                    .py_3()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("No workspace ports detected"))
                    .into_any_element(),
            );
        }
        for (number, (path, name, listeners)) in groups.into_iter().enumerate() {
            let there = path.clone();
            let go = action(
                ("port-go", number),
                IconName::Folder,
                tr("Go to Worktree").to_owned(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.go_to_port_owner(there.clone(), window, cx);
            }));
            rows.push(
                heading(name, listeners.len(), cx)
                    .child(div().flex_1())
                    .child(go)
                    .into_any_element(),
            );
            for listener in &listeners {
                rows.push(Self::port_row(at, Some(&path), listener, cx).into_any_element());
                at += 1;
            }
        }
        let external = self.usage.external_ports();
        let open = self.usage.ports.external;
        rows.push(
            heading(tr("External Ports").to_owned(), external.len(), cx)
                .id("ports-external")
                .debug_selector(|| "ports-external".to_owned())
                .cursor_pointer()
                .child(gpui_kit::component::Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.usage.ports.external = !this.usage.ports.external;
                    cx.notify();
                }))
                .into_any_element(),
        );
        if open {
            for listener in external {
                rows.push(Self::port_row(at, None, listener, cx).into_any_element());
                at += 1;
            }
        }
        rows
    }

    /// The card over the status bar, while it is shown.
    pub(super) fn ports_card(&self, cx: &Context<Self>) -> Option<Deferred> {
        if !self.usage.ports.card {
            return None;
        }
        let workspace = self.usage.ports();
        let external = self.usage.external_ports().len();
        let card = div()
            .id("ports-card")
            .debug_selector(|| "ports-card".to_owned())
            .track_focus(&self.usage_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_ports_card(window, cx);
                }
            }))
            .occlude()
            .absolute()
            .right_2()
            .bottom_7()
            .w(px(384.))
            .max_h(relative(0.8))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_xs()
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px_2()
                    .py_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr("Ports")))
                    .child(div().text_color(cx.theme().muted_foreground).child(trf(
                        "{} workspace · {} external",
                        &[&workspace.to_string(), &external.to_string()],
                    ))),
            )
            .when_some(self.usage.ports.said.clone(), |card, said| {
                card.child(div().px_2().text_color(cx.theme().danger).child(said))
            })
            .children(self.port_lists(cx));
        // A press beside the card closes it.
        let around = div()
            .id("ports-around")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_ports_card(window, cx)),
            );
        Some(deferred(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(around)
                .child(card),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::url_of;

    #[test]
    fn a_port_is_opened_over_tls_where_that_is_usual() {
        assert_eq!(url_of("localhost:3000", 3000), "http://localhost:3000");
        assert_eq!(url_of("[::1]:8443", 8443), "https://[::1]:8443");
    }
}
