//! The browser of an SSH workspace in the window: through what its pages go, the sign of it beside the address, what
//! is shown while the host cannot take them, and the tabs of the several browsers.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7, what is shown, said and done:
//! `src/renderer/src/components/browser-pane/assemble-chrome/feedback/browser-egress-indicator.tsx`,
//! `.../profile-routing/ssh-routed-browser-page-gate.tsx`, `.../profile-routing/use-ssh-workspace-browser-route.ts`,
//! `src/renderer/src/components/browser-pane/describe-page/browser-page-url-display.ts` and
//! `src/renderer/src/components/settings/browser/routing/BrowserSshWorkspaceRoutingSetting.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Ask, Browser, Shown, slots};
use crate::browser::route::{self as egress, Problem, Route};
use crate::browser::tabs::{self, SSH, Tabs};
use crate::browser::{
    BrowserTab, owner, profile_directory, profile_roots, profiles, routed_directory,
};
use crate::config::{BrowserConfig, Config, SshEgress};
use crate::i18n::{tr, trf};
use crate::relay::Relay;
use crate::saved::SavedBrowser;
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::floating::FLOATING;
use crate::workbench::settings::Section;

/// The setting of the hosts whose workspaces browse from this computer.
const FROM_HERE: &str = "browser.ssh_workspaces_from_this_device";

/// The setting of the hosts whose refusal to forward was passed over.
const UNCHECKED: &str = "browser.ssh_workspaces_unchecked";

/// The workspace whose tabs the view shows, and through what they reach the network.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::workbench) struct Spot {
    /// What its tabs are kept as.
    pub(super) key: String,
    /// The SSH host of an SSH workspace.
    pub(in crate::workbench) host: Option<String>,
    /// Its pages go through that host.
    pub(in crate::workbench) routed: bool,
}

impl Spot {
    /// The SSH host that its pages go through.
    pub(super) fn through(&self) -> Option<&str> {
        self.host.as_deref().filter(|_| self.routed)
    }
}

/// Why the pages of a workspace cannot be shown, and what was asked of them.
pub(super) struct Gate {
    pub(super) problem: Problem,
    pub(super) asked: Vec<Ask>,
}

/// The tabs of one browser, and which workspace each of them is of.
pub(super) type TabsOf = (Vec<BrowserTab>, Tabs);

/// What came of what was asked.
pub(super) enum Done {
    Shown(Box<Shown>),
    Gated(Spot, Gate),
}

/// The directory of the profile that what is asked goes to, with its browser held by this window. Through a route, the
/// host is first seen to take it, when `check` says to and that was not passed over, and the browser is one that is
/// proven to go there.
pub(super) fn ready(
    config: &BrowserConfig,
    route: Option<&Route>,
    check: bool,
    unchecked: bool,
    relay: Option<&Relay>,
) -> Result<Result<PathBuf, Problem>, String> {
    let (name, program) = (config.profile.as_deref(), config.program.as_deref());
    let Some(route) = route else {
        let profile = profile_directory(name, program)?;
        owner::held_by_this_process(&profile)?;
        return Ok(Ok(profile));
    };
    let profile = routed_directory(name, program, &route.host)?;
    owner::held_by_this_process(&profile)?;
    if check && !unchecked {
        match egress::probe(route) {
            Ok(()) => egress::keep_relay(route, None),
            // As Orca, a host that refuses to forward is asked to dial for itself, where our relay runs there.
            Err(Problem::ForwardingBlocked) => {
                let command = relay
                    .and_then(|relay| relay.tunnel(&route.reach(), &route.ssh))
                    .ok_or(Problem::ForwardingBlocked);
                match command {
                    Ok(command) => egress::keep_relay(route, Some(command)),
                    Err(problem) => return Ok(Err(problem)),
                }
            }
            Err(problem) => return Ok(Err(problem)),
        }
    }
    let route = egress::as_found(route);
    Ok(match egress::ensure(&profile, program, &route) {
        Ok(()) => Ok(profile),
        Err(error) => Err(Problem::Failed(error)),
    })
}

/// What is said of a page that did not load: through a host, that it did, and whether the host is there.
pub(super) fn hinted(route: Option<&Route>, error: String) -> String {
    let Some(route) = route.filter(|_| error.contains("net::")) else {
        return error;
    };
    if matches!(egress::probe(route), Err(Problem::SshUnavailable(_))) {
        let down = tr(
            "This page loads through the workspace's SSH host, which isn't connected right now.",
        );
        return format!("{down} ({error})");
    }
    let hint = tr(
        "This page browses through the workspace's SSH host — the host may be disconnected or unable to reach this site.",
    );
    format!("{error}. {hint}")
}

/// Whether the tabs of `owner` are brought back with those of `kept`: an SSH workspace brings back its own, and those
/// of this computer come back together.
pub(super) fn same_kind(kept: &SavedBrowser, owner: &str) -> bool {
    match kept.workspaces.first() {
        Some(key) if key.starts_with(SSH) => owner == key,
        _ => !owner.starts_with(SSH),
    }
}

/// The pages of `saved` at the places that are `wanted`, as they were; nothing when there is none.
pub(super) fn part(saved: &SavedBrowser, wanted: impl Fn(usize) -> bool) -> Option<SavedBrowser> {
    let taken: Vec<usize> = (0..saved.pages.len()).filter(|&at| wanted(at)).collect();
    if taken.is_empty() {
        return None;
    }
    let place = |old: &usize| taken.iter().position(|at| at == old);
    Some(SavedBrowser {
        pages: taken.iter().map(|&at| saved.pages[at].clone()).collect(),
        shown: place(&saved.shown).unwrap_or_default(),
        viewports: taken
            .iter()
            .filter_map(|&at| saved.viewports.get(at).cloned())
            .collect(),
        workspaces: taken
            .iter()
            .filter_map(|&at| saved.workspaces.get(at).cloned())
            .collect(),
        fronts: saved.fronts.iter().filter_map(place).collect(),
        profiles: taken
            .iter()
            .filter_map(|&at| saved.profiles.get(at).cloned())
            .collect(),
    })
}

impl Browser {
    /// The sizes of the tabs of one browser, `of_shown`, with those of the tabs of the others.
    pub(super) fn with_parked(&self, mut of_shown: super::Viewports) -> super::Viewports {
        let others = self.parked.values().flat_map(|(tabs, _)| tabs);
        for tab in others {
            if let Some(screen) = self.viewports.get(&tab.id) {
                of_shown.insert(tab.id.clone(), screen);
            }
        }
        of_shown
    }

    /// The host is being reached for the first time.
    pub(super) fn is_connecting(&self) -> bool {
        self.spot.routed
            && self
                .spot
                .host
                .as_ref()
                .is_some_and(|host| !self.verified.contains(host))
    }

    /// The pages to open again after a restart: those of every browser, and those of before that are not back.
    pub(in crate::workbench) fn pages_to_keep(&self, longest: usize) -> Option<SavedBrowser> {
        let current = (&self.at, &self.tabs, &self.owners);
        let others = self.parked.iter();
        let others = others.map(|(slot, (tabs, owners))| (slot, tabs, owners));
        let mut all = Vec::new();
        for (slot, tabs, owners) in std::iter::once(current).chain(others) {
            for tab in tabs {
                // A browser that is not looked at may hold an empty tab of no workspace, which nobody opened.
                if *slot != self.at && owners.owner(&tab.id).is_none() && tab.url == "about:blank" {
                    continue;
                }
                all.push((slot, tab, owners));
            }
        }
        all.sort_by_key(|(_, tab, _)| self.ranks.get(&tab.id).copied().unwrap_or(usize::MAX));
        let mut saved = SavedBrowser {
            pages: Vec::new(),
            shown: 0,
            viewports: Vec::new(),
            workspaces: Vec::new(),
            fronts: Vec::new(),
            profiles: Vec::new(),
        };
        for (at, (slot, tab, owners)) in all.into_iter().enumerate() {
            if tab.id == self.shown {
                saved.shown = at;
            }
            let owner = owners.owner(&tab.id);
            if owner.and_then(|owner| owners.shown(owner)) == Some(tab.id.as_str()) {
                saved.fronts.push(at);
            }
            saved.pages.push(if tab.url.len() > longest {
                "about:blank".to_owned()
            } else {
                tab.url.clone()
            });
            let screen = self.viewports.get(&tab.id);
            saved
                .viewports
                .push(screen.map(|screen| screen.id.to_owned()));
            saved.workspaces.push(owner.unwrap_or_default().to_owned());
            saved.profiles.push(slot.profile.clone());
        }
        if let Some(kept) = &self.kept {
            let before = saved.pages.len();
            if before == 0 {
                return self.kept.clone();
            }
            saved.pages.extend(kept.pages.iter().cloned());
            let of = |at| kept.viewports.get(at).cloned().unwrap_or_default();
            saved.viewports.extend((0..kept.pages.len()).map(of));
            let of = |at| kept.workspaces.get(at).cloned().unwrap_or_default();
            saved.workspaces.extend((0..kept.pages.len()).map(of));
            let of = |at| kept.profiles.get(at).cloned().unwrap_or_default();
            saved.profiles.extend((0..kept.pages.len()).map(of));
            saved
                .fronts
                .extend(kept.fronts.iter().map(|at| at + before));
        }
        if saved.pages.is_empty() {
            return None;
        }
        if saved.viewports.iter().all(Option::is_none) {
            saved.viewports.clear();
        }
        if saved.workspaces.iter().all(String::is_empty) {
            saved.workspaces.clear();
        }
        if saved.profiles.iter().all(String::is_empty) {
            saved.profiles.clear();
        }
        Some(saved)
    }
}

/// The address of `url` with no scheme's host and port, and those, when it is a web address of the machine itself.
fn loopback(url: &str) -> Option<(&str, u16, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let usual = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, after) = rest.split_at(end);
    let authority = authority.rsplit_once('@').map_or(authority, |(_, at)| at);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, port.parse().ok()?),
        _ => (authority, usual),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let own = host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
    own.then_some((scheme, port, after))
}

impl Workbench {
    /// The settings of the browser, from the files that the settings page writes.
    pub(in crate::workbench) fn browser_config(&self) -> Result<BrowserConfig, String> {
        let config = self
            .settings
            .files
            .as_ref()
            .map_or_else(Config::load, |files| {
                Config::load_from(Some(&files.user), &files.managed)
            });
        config.map(|config| config.browser)
    }

    /// What the tabs of the workspace in front are kept as.
    pub(in crate::workbench) fn browser_key(&self) -> String {
        if self.browser_shown_in_panel() {
            return FLOATING.to_owned();
        }
        self.workspace_key()
    }

    fn workspace_key(&self) -> String {
        let host = self.tab().and_then(|tab| tab.host.as_ref());
        host.map_or_else(
            || tabs::key(self.workspace().path.as_deref()),
            |place| tabs::ssh_key(&place.host, place.directory.as_deref()),
        )
    }

    /// The workspace in front, as the browser takes it: that of the terminal that is shown, which may be on an SSH
    /// host.
    pub(in crate::workbench) fn browser_spot(&self) -> Spot {
        if self.browser_shown_in_panel() {
            return Spot {
                key: self.browser_key(),
                host: None,
                routed: false,
            };
        }
        self.workspace_spot()
    }

    /// The workspace in front, whatever the floating terminal shows.
    pub(in crate::workbench) fn workspace_spot(&self) -> Spot {
        let host = self.tab().and_then(|tab| tab.host.as_ref());
        let host = host.map(|place| place.host.clone());
        // Settings that cannot be read leave a host's pages with the host.
        let routed = host.as_ref().is_some_and(|host| {
            let config = self.browser_config().unwrap_or_default();
            config.through_host(host)
        });
        Spot {
            key: self.workspace_key(),
            host,
            routed,
        }
    }

    /// How the browser of `spot` gets to its host; nothing for one that goes from this computer.
    pub(super) fn route_of(
        &self,
        spot: &Spot,
        config: &BrowserConfig,
    ) -> Result<Option<Route>, Problem> {
        let Some(host) = spot.host.as_ref().filter(|host| config.through_host(host)) else {
            return Ok(None);
        };
        let ssh = self
            .ssh()
            .ok_or_else(|| Problem::SshUnavailable("ssh".to_owned()))?;
        Ok(Some(Route::new(host, ssh, self.reach(host))))
    }

    /// The pages of before the restart that go the way the workspace in front does, by the profile they are of.
    pub(super) fn kept_by_profile(&self) -> BTreeMap<String, slots::Kept> {
        let Some(kept) = &self.browser.kept else {
            return BTreeMap::new();
        };
        let spot = &self.browser.spot;
        let here = |owner: &str| match &spot.host {
            Some(_) => owner == spot.key,
            None => !owner.starts_with(SSH),
        };
        slots::by_profile(kept, here, &self.usual_profile())
    }

    /// The pages of `restored`, which were of `profile`, are back.
    pub(super) fn forget_kept(&mut self, restored: &SavedBrowser, profile: &str) {
        let usual = self.usual_profile();
        let kept = self.browser.kept.take();
        self.browser.kept = kept.and_then(|kept| {
            part(&kept, |at| {
                let owner = kept.workspaces.get(at).map_or("", String::as_str);
                let of = kept.profiles.get(at).map_or("", String::as_str);
                let of = if of.is_empty() { &usual } else { of };
                !same_kind(restored, owner) || of != profile
            })
        });
    }

    /// Say why the pages of `spot` cannot be shown, when it is still in front.
    pub(super) fn take_gate(&mut self, spot: &Spot, mut gate: Gate) {
        if let Some(host) = &spot.host {
            self.browser.verified.remove(host);
        }
        if *spot != self.browser.spot {
            return;
        }
        // What was asked while the host was reached waits with the rest.
        gate.asked.extend(self.browser.waiting.drain(..));
        self.browser.picture = None;
        self.browser.gate = Some(gate);
    }

    /// Ask again what the gate held back.
    fn retry_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gate) = self.browser.gate.take() else {
            return;
        };
        let again = gate.asked.into_iter().filter(|ask| {
            matches!(
                ask,
                Ask::Open(_) | Ask::Link(_) | Ask::NewTab | Ask::Reload | Ask::Turn
            )
        });
        let mut again: Vec<Ask> = again.collect();
        if again.is_empty() {
            again.push(Ask::Turn);
        }
        for ask in again {
            self.browse(ask, window, cx);
        }
        cx.notify();
    }

    /// Put `host` on the list of the setting `key`, or take it off.
    fn list_host(
        &mut self,
        key: &str,
        host: &str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = self.browser_config().unwrap_or_default();
        let mut hosts = if key == FROM_HERE {
            config.ssh_workspaces_from_this_device
        } else {
            config.ssh_workspaces_unchecked
        };
        hosts.retain(|other| other != host);
        if on {
            hosts.push(host.to_owned());
        }
        let hosts: toml_edit::Array = hosts.iter().map(String::as_str).collect();
        let value = (!hosts.is_empty()).then(|| toml_edit::Value::Array(hosts));
        self.put_setting(key, value, window, cx);
    }

    fn try_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.browser.spot.host.clone() else {
            return;
        };
        self.list_host(UNCHECKED, &host, true, window, cx);
        self.retry_route(window, cx);
    }

    fn browse_locally(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.browser.spot.host.clone() else {
            return;
        };
        let gate = self.browser.gate.take();
        self.list_host(FROM_HERE, &host, true, window, cx);
        self.browser.gate = gate;
        self.retry_route(window, cx);
    }

    /// Browse through `host` again.
    pub(super) fn use_host(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.list_host(FROM_HERE, host, false, window, cx);
        if self.browser.is_made() {
            self.turn_browser(window, cx);
        }
        cx.notify();
    }

    /// A host that was passed over did not give a page: it is checked again.
    pub(super) fn check_again(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.verified.remove(host);
        let config = self.browser_config().unwrap_or_default();
        if config.ssh_workspaces_unchecked.iter().any(|h| h == host) {
            self.list_host(UNCHECKED, host, false, window, cx);
        }
    }

    /// Forget what the browser keeps for a host that was removed.
    pub(in crate::workbench) fn forget_browser_of(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.browser.verified.remove(host);
        let config = self.browser_config().unwrap_or_default();
        for (key, hosts) in [
            (FROM_HERE, &config.ssh_workspaces_from_this_device),
            (UNCHECKED, &config.ssh_workspaces_unchecked),
        ] {
            if hosts.iter().any(|h| h == host) {
                self.list_host(key, host, false, window, cx);
            }
        }
        // Tests do not touch the profiles of the person.
        if cfg!(test) {
            return;
        }
        let host = host.to_owned();
        cx.background_spawn(async move {
            let removed = profile_roots(config.program.as_deref())
                .and_then(|(root, _)| profiles::remove_host(&root, &host));
            if let Err(error) = removed {
                eprintln!("orcxide: {error}");
            }
        })
        .detach();
    }

    /// What the browser of this computer is given of the page at `url`: through a host, its `localhost` is reached
    /// here only by a forward of that port.
    pub(super) fn outside_url(&self, url: &str) -> Option<String> {
        let host = self.browser.spot.host.as_ref();
        let Some(host) = host.filter(|_| self.browser.spot.routed) else {
            return Some(url.to_owned());
        };
        let Some((scheme, port, after)) = loopback(url) else {
            return Some(url.to_owned());
        };
        let local = self.usage.ports.ssh.local_port_of(host, port)?;
        Some(format!("{scheme}://127.0.0.1:{local}{after}"))
    }

    /// The sign beside the address of where the pages come from.
    pub(super) fn egress_indicator(&self, cx: &Context<Self>) -> AnyElement {
        let spot = &self.browser.spot;
        let Some(host) = spot.host.clone() else {
            return div()
                .debug_selector(|| "egress-none".to_owned())
                .flex_none()
                .child(
                    Icon::new(IconName::Globe)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
                .into_any_element();
        };
        let routed = spot.routed;
        let (icon, id, description, detail) = if routed {
            (
                IconName::Server,
                "egress-ssh",
                trf("Browsing through {}", &[&host]),
                trf("Traffic and DNS route through {}.", &[&host]),
            )
        } else {
            (
                IconName::Monitor,
                "egress-local",
                tr("Browsing from this device").to_owned(),
                trf("Uses this device's network, not {}.", &[&host]),
            )
        };
        let config = self.browser_config().unwrap_or_default();
        let offer = !routed && config.ssh_workspaces == SshEgress::Host;
        let trigger = Button::new(id)
            .debug_selector(move || id.to_owned())
            .icon(icon)
            .ghost()
            .xsmall()
            .tooltip(description.clone());
        let workbench = cx.weak_entity();
        Popover::new("egress")
            .anchor(Anchor::TopLeft)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let (settings, again) = (workbench.clone(), workbench.clone());
                let (closed, used) = (popover.clone(), popover);
                let host = host.clone();
                div()
                    .w(px(280.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(description.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(detail.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                Button::new("egress-settings")
                                    .debug_selector(|| "egress-settings".to_owned())
                                    .link()
                                    .xsmall()
                                    .label(tr("Routing settings"))
                                    .on_click(move |_, window, cx| {
                                        closed.update(cx, |it, cx| it.dismiss(window, cx));
                                        let _ = settings.update(cx, |this, cx| {
                                            this.open_settings_at(Section::Browser, window, cx);
                                        });
                                    }),
                            )
                            .when(offer, |row| {
                                row.child(
                                    Button::new("egress-use-host")
                                        .debug_selector(|| "egress-use-host".to_owned())
                                        .link()
                                        .xsmall()
                                        .label(trf("Use {}", &[&host]))
                                        .on_click(move |_, window, cx| {
                                            used.update(cx, |it, cx| it.dismiss(window, cx));
                                            let _ = again.update(cx, |this, cx| {
                                                this.use_host(&host, window, cx);
                                            });
                                        }),
                                )
                            }),
                    )
            })
            .into_any_element()
    }

    /// What is shown in place of a page that the host cannot take.
    pub(super) fn route_gate(gate: &Gate, cx: &Context<Self>) -> Stateful<Div> {
        let (title, said, details) = match &gate.problem {
            Problem::ForwardingBlocked => (
                "The SSH server blocks browser traffic",
                "This server refuses TCP forwarding (often “AllowTcpForwarding no” in its sshd config), which browsing through it requires. Ask its administrator to allow forwarding, or browse from this device instead.",
                None,
            ),
            Problem::SshUnavailable(error) => (
                "SSH connection unavailable",
                "Pages in this workspace browse through its SSH host, and that connection isn't available right now. Reconnect the host, then retry.",
                Some(error),
            ),
            Problem::Failed(error) => (
                "SSH browser routing unavailable",
                "Pages in this workspace browse through its SSH host, and routing could not be set up.",
                Some(error),
            ),
        };
        let blocked = gate.problem == Problem::ForwardingBlocked;
        let muted = cx.theme().muted_foreground;
        let action = |id: &'static str,
                      label: &'static str,
                      then: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            button(id, tr(label), false, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| then(this, window, cx)))
        };
        div()
            .id("browser-route-gate")
            .debug_selector(|| "browser-route-gate".to_owned())
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .px_6()
            .child(Icon::new(IconName::Globe).text_color(muted))
            .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
            .child(div().max_w(px(420.)).text_color(muted).child(tr(said)))
            // What `ssh` said, for who can use it.
            .children(details.map(|error| {
                div()
                    .max_w(px(420.))
                    .text_xs()
                    .text_color(muted)
                    .child(error.clone())
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_2()
                    .child(action("route-retry", "Retry", Self::retry_route))
                    .when(blocked, |row| {
                        row.child(action("route-anyway", "Try anyway", Self::try_anyway))
                    })
                    .child(action(
                        "route-locally",
                        "Browse locally",
                        Self::browse_locally,
                    )),
            )
    }

    /// Under "SSH workspaces" in the settings: the hosts that browse from this computer.
    pub(in crate::workbench) fn ssh_route_cards(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let config = self.browser_config().unwrap_or_default();
        let hosts = config.ssh_workspaces_from_this_device;
        if hosts.is_empty() {
            return Vec::new();
        }
        let rows = hosts.iter().enumerate().map(|(at, host)| {
            let host = host.clone();
            div()
                .flex()
                .justify_between()
                .gap_2()
                .child(div().min_w_0().truncate().child(host.clone()))
                .child(
                    button(("ssh-route-use", at), tr("Use SSH host"), false, cx)
                        .debug_selector(move || format!("ssh-route-use-{at}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.use_host(&host, window, cx);
                        })),
                )
        });
        vec![
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .children(rows)
                .into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::{SavedBrowser, loopback, part, same_kind};
    use crate::browser::tabs::SSH;

    fn saved(pages: &[(&str, &str)]) -> SavedBrowser {
        SavedBrowser {
            pages: pages.iter().map(|(url, _)| (*url).to_owned()).collect(),
            shown: 0,
            viewports: Vec::new(),
            workspaces: pages.iter().map(|(_, owner)| (*owner).to_owned()).collect(),
            fronts: Vec::new(),
            profiles: Vec::new(),
        }
    }

    #[test]
    fn the_pages_of_ssh_workspaces_are_not_brought_back_on_this_computer() {
        let mut all = saved(&[
            ("http://here/", "/w"),
            ("http://localhost:1/", "ssh:a\n/r"),
            ("http://localhost:2/", "ssh:b\n/r"),
        ]);
        all.fronts = vec![0, 2];
        let owners = all.workspaces.clone();
        let local = part(&all, |at| !owners[at].starts_with(SSH)).expect("local");
        assert_eq!(local.pages, ["http://here/"]);
        let b = part(&all, |at| owners[at] == "ssh:b\n/r").expect("b");
        assert_eq!(
            (b.pages.clone(), b.fronts.clone()),
            (vec!["http://localhost:2/".to_owned()], vec![0])
        );
        assert!(same_kind(&b, "ssh:b\n/r"));
        assert!(!same_kind(&b, "ssh:a\n/r") && !same_kind(&b, "/w"));
        assert!(same_kind(&local, "") && !same_kind(&local, "ssh:a\n/r"));
    }

    #[test]
    fn localhost_of_a_host_is_known_in_an_address() {
        assert_eq!(
            loopback("http://localhost:3000/a?b"),
            Some(("http", 3000, "/a?b"))
        );
        assert_eq!(loopback("https://127.0.0.2"), Some(("https", 443, "")));
        assert_eq!(loopback("http://u@[::1]:8/"), Some(("http", 8, "/")));
        assert_eq!(loopback("http://app.localhost/"), Some(("http", 80, "/")));
        assert_eq!(loopback("http://0.0.0.0:5/"), Some(("http", 5, "/")));
        assert_eq!(loopback("http://localhost.example.com/"), None);
        assert_eq!(loopback("http://10.0.0.1/"), None);
        assert_eq!(loopback("file:///etc/hosts"), None);
    }
}
