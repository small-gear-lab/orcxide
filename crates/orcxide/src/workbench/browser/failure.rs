//! What stands in place of a page that did not load: what went wrong, "Retry", the passing of a certificate warning,
//! and the loading again by itself of one that may come.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/browser-pane/navigate/browser-load-failure-overlay.tsx`,
//! `browser-load-failure-auto-retry.tsx` and `browser-notices.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Ask;
use crate::browser::Place;
use crate::browser::failure::{Description, Failure, Kind, Recovery, Refusal, describe, refusal};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::ssh_hosts::Link;

/// How long until the next loading again: a server that a developer runs comes up in seconds, and a refused attempt
/// costs little.
const DELAYS: [u64; 5] = [1, 1, 2, 3, 5];
const ATTEMPTS: u32 = 120;

pub(super) struct Failed {
    failure: Failure,
    /// The address and what went wrong with it: the same again keeps the waits where they are.
    key: (String, Kind),
    attempts: u32,
    /// Loads the page again after a while, for as long as this is kept.
    waiting: Option<Task<()>>,
}

fn title(description: &Description) -> String {
    let host = description.host.clone().unwrap_or_default();
    match description.kind {
        Kind::Certificate => tr("Connection isn't secure").to_owned(),
        Kind::NotRunning => trf("Nothing is running on {} yet", &[&host]),
        Kind::Refused => trf("{} refused to connect", &[&host]),
        Kind::Dns => trf("Couldn't find {}", &[&host]),
        Kind::Offline => tr("You're offline").to_owned(),
        Kind::Timeout => trf("{} took too long to respond", &[&host]),
        Kind::Reset => trf("The connection to {} was interrupted", &[&host]),
        Kind::RouteDown => tr("Can't reach the SSH host").to_owned(),
        Kind::Blocked => trf("{} is blocked", &[&host]),
        Kind::Other if description.host.is_some() => trf("Can't reach {}", &[&host]),
        Kind::Other => tr("Can't load this page").to_owned(),
    }
}

/// The sentence under the headline, where it adds something.
fn said(description: &Description, error: &str, routed: bool) -> Option<String> {
    if let Some(refused) = refusal(error) {
        let host = description.host.clone();
        let host = host.unwrap_or_else(|| tr("this address").to_owned());
        let text = match refused {
            Refusal::Name => "The certificate doesn't match {}.",
            Refusal::Date => "The certificate for {} isn't valid at the current date and time.",
            Refusal::Authority => {
                "orcxide doesn't trust the authority that issued the certificate for {}."
            }
            Refusal::Unverified => "orcxide couldn't verify the certificate for {}.",
        };
        return Some(trf(text, &[&host]));
    }
    if routed && description.kind == Kind::NotRunning {
        return Some(tr("Start the dev server on the workspace's SSH host.").to_owned());
    }
    if routed && description.kind == Kind::Other {
        return Some(tr("This page browses through the workspace's SSH host — the host may be disconnected or unable to reach this site.").to_owned());
    }
    let text = match description.kind {
        Kind::NotRunning => "Start the dev server for this address.",
        Kind::Refused => "The site may be down, or the address may be wrong.",
        Kind::Dns => "Check the address for typos.",
        Kind::RouteDown => {
            "This page loads through the workspace's SSH host, which isn't connected right now."
        }
        Kind::Blocked => {
            "An extension blocked this page. To open it, allow this site in the extension, then retry."
        }
        _ => return None,
    };
    Some(tr(text).to_owned())
}

fn waits_for(description: &Description) -> &'static str {
    match (description.recovery, description.kind) {
        (Some(Recovery::Online), _) => tr("Reloads when you're back online"),
        (_, Kind::RouteDown) => tr("Reloads when the SSH host reconnects"),
        (_, Kind::NotRunning) => tr("Reloads when the server starts"),
        _ => tr("Reloads when the server responds"),
    }
}

impl Workbench {
    /// Whether the page goes through an SSH host, and if so whether that host is connected.
    fn failure_route(&self) -> Option<bool> {
        let host = self.browser.at.host.as_ref()?;
        // Without connections of the window there is nothing that says otherwise.
        let kept = self.hosts.links.keeping.is_some();
        Some(!kept || matches!(self.hosts.links.states.get(host), Some(Link::Connected)))
    }

    fn describe_failure(&self, error: &str) -> Description {
        describe(error, &self.browser.place.url, self.failure_route())
    }

    /// Follow what was asked to the page at `place`, which is in the history unless it did not load.
    pub(super) fn show_loaded(
        &mut self,
        place: Place,
        failure: Option<Failure>,
        title: &str,
        other: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loaded = failure.is_none();
        if loaded {
            self.visited(&place.url, title, cx);
        }
        self.show_place(place, other, window, cx);
        self.take_failure(failure, window, cx);
        if loaded {
            self.consider_sign_in(cx);
        }
    }

    /// What the page that is shown says of how it loaded.
    pub(super) fn take_failure(
        &mut self,
        failure: Option<Failure>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(failure) = failure else {
            self.browser.failed = None;
            return;
        };
        let description = self.describe_failure(&failure.error);
        let key = (self.browser.place.url.clone(), description.kind);
        if let Some(failed) = self.browser.failed.as_mut()
            && failed.key == key
        {
            failed.failure = failure;
            return;
        }
        let waiting = description.recovery.map(|_| {
            cx.spawn_in(window, async move |this, cx| {
                let mut attempts = 0;
                while attempts < ATTEMPTS {
                    let at = usize::try_from(attempts).unwrap_or(usize::MAX);
                    let seconds = DELAYS[at.min(DELAYS.len() - 1)];
                    cx.background_executor()
                        .timer(Duration::from_secs(seconds))
                        .await;
                    let Ok(tried) = this.update_in(cx, Self::try_the_page_again) else {
                        return;
                    };
                    attempts += u32::from(tried);
                }
                let _ = this.update(cx, |this, cx| {
                    if let Some(failed) = this.browser.failed.as_mut() {
                        failed.attempts = ATTEMPTS;
                        cx.notify();
                    }
                });
            })
        });
        self.browser.failed = Some(Failed {
            failure,
            key,
            attempts: 0,
            waiting,
        });
    }

    /// Load the page again, when it is seen and nothing else is asked of it. Whether it was.
    fn try_the_page_again(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let seen = self.view_shown(crate::groups::Item::Browser);
        if !seen || self.browser.busy || !self.browser.waiting.is_empty() {
            return false;
        }
        self.browse(Ask::Reload, window, cx);
        true
    }

    /// The buttons of a page that did not load.
    fn failure_actions(
        &self,
        failed: &Failed,
        description: &Description,
        cx: &Context<Self>,
    ) -> Div {
        let certificate = description.kind == Kind::Certificate;
        let url = self.browser.place.url.clone();
        let external = url.starts_with("http://") || url.starts_with("https://");
        let act = |id: &'static str, label: &'static str, primary: bool| {
            button(id, label, primary, cx).debug_selector(move || id.to_owned())
        };
        let retry = act(
            "load-failure-retry",
            tr("Retry"),
            !(certificate && external),
        )
        .on_click(cx.listener(|this, _, window, cx| this.browse(Ask::Reload, window, cx)));
        let proceed = (certificate && failed.failure.can_proceed).then(|| {
            let connecting = self.browser.busy;
            let label = if connecting {
                tr("Connecting…")
            } else {
                tr("Proceed Anyway (Unsafe)")
            };
            act("load-failure-proceed", label, false)
                .border_color(transparent_black())
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.browser.busy {
                        this.browse(Ask::Proceed, window, cx);
                    }
                }))
        });
        let outside = (certificate && external).then(|| {
            let url = url.clone();
            act("load-failure-outside", tr("Open Externally"), true)
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
        });
        // A host that was passed over is checked again.
        let recheck = (!certificate)
            .then(|| self.browser.at.host.clone())
            .flatten()
            .filter(|host| {
                let config = self.browser_config().unwrap_or_default();
                config.ssh_workspaces_unchecked.contains(host)
            })
            .map(|host| {
                act("load-failure-recheck", tr("Run connection check"), false)
                    .border_color(transparent_black())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.check_again(&host, window, cx);
                        this.browse(Ask::Turn, window, cx);
                    }))
            });
        div()
            .mt_4()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(outside)
            .child(retry)
            .children(proceed)
            .children(recheck)
    }

    /// What is shown in place of a page that did not load.
    pub(super) fn failure_view(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let failed = self.browser.failed.as_ref()?;
        let error = &failed.failure.error;
        let description = self.describe_failure(error);
        let actions = self.failure_actions(failed, &description, cx);
        let muted = cx.theme().muted_foreground;
        let retries = failed.waiting.is_some() && failed.attempts < ATTEMPTS;
        let view = div()
            .id("browser-load-failure")
            .debug_selector(|| "browser-load-failure".to_owned())
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_center()
            .px_8()
            .child(
                div()
                    .w_full()
                    .max_w(px(512.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title(&description)),
                    )
                    .children(
                        said(&description, error, self.browser.at.host.is_some())
                            .map(|text| div().text_sm().text_color(muted).child(text)),
                    )
                    .when(!error.is_empty(), |view| {
                        view.child(
                            div()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(muted)
                                .child(error.clone()),
                        )
                    })
                    .child(actions)
                    .when(retries, |view| {
                        view.child(
                            div()
                                .mt_2()
                                .text_xs()
                                .text_color(muted)
                                .child(waits_for(&description)),
                        )
                    }),
            );
        Some(view)
    }
}
