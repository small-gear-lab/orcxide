//! The figures in the status bar, and the card that opens from them.
//!
//! What is shown, and its wording, is that of Orca (<https://github.com/stablyai/orca>), commit f1b336028, in
//! `src/renderer/src/components/status-bar/usage/`: `StatusBarProviderSegment.tsx`, `provider-usage-panel.tsx`,
//! `provider-extra-usage-section.tsx`, `usage-health-tone.ts`, `usage-reset-caption.ts`, and
//! `src/shared/agent-usage/status-copy/usage-error-copy.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::Limit;
use orcxide_core::rate_limits::{Extra, Failure, Reading, Status};

use super::{ChatAccount, Provider, Span, Workbench, in_status_bar, now};
use crate::config::Percentage;
use crate::i18n::{tr, trf};

/// How long the figures of an idle login are shown without a warning.
const CALM_FOR: u64 = 30 * 60;

/// "47m", "3h 54m" or "6d 7h".
pub(in crate::workbench) fn duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (hours, days) = (minutes / 60, minutes / 1440);
    let pair = |large: u64, unit: &str, small: u64, lower: &str| {
        if small == 0 {
            format!("{large}{unit}")
        } else {
            format!("{large}{unit} {small}{lower}")
        }
    };
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => pair(hours, "h", minutes % 60, "m"),
        _ => pair(days, "d", hours % 24, "h"),
    }
}

/// The length of a window, as `5h` or `wk`.
fn length(minutes: u64) -> String {
    match minutes {
        10080 => "wk".to_owned(),
        m if m < 60 => format!("{m}m"),
        m if m % 10080 == 0 => format!("{}wk", m / 10080),
        m if m % 1440 == 0 => format!("{}d", m / 1440),
        m if m % 60 == 0 => format!("{}h", m / 60),
        m => format!("{m}m"),
    }
}

/// The number that is shown: what is used, or what is left.
fn shown(used: f64, percentage: Percentage) -> u32 {
    let mut used_whole = 0;
    while used_whole < 100 && f64::from(used_whole) + 0.5 <= used {
        used_whole += 1;
    }
    match percentage {
        Percentage::Used => used_whole,
        Percentage::Remaining => 100 - used_whole,
    }
}

/// What a window is called in the status bar: the time until it starts again, or its length.
fn short_name(span: Span, limit: &Limit, now: u64) -> String {
    if span == Span::Fable {
        return tr("Fable").to_owned();
    }
    match limit.resets {
        Some(at) if at <= now => tr("now").to_owned(),
        Some(at) => duration(at - now),
        None => length(limit.minutes),
    }
}

fn long_name(span: Span, limit: &Limit) -> String {
    match span {
        Span::Session => length(limit.minutes),
        Span::Weekly => tr("Weekly").to_owned(),
        Span::Fable => tr("Fable").to_owned(),
        Span::Monthly => tr("Monthly").to_owned(),
    }
}

fn money(amount: f64, currency: &str) -> String {
    match currency {
        "USD" => format!("${amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

/// The short word for what went wrong.
fn label(provider: Provider, failure: Option<Failure>) -> &'static str {
    match (provider, failure) {
        (Provider::Claude, Some(Failure::StaleToken)) => tr("Updates when Claude runs"),
        (Provider::Claude, Some(Failure::CliUnavailable | Failure::UsageUnavailable)) => {
            tr("Usage unavailable")
        }
        (Provider::Claude, Some(Failure::MissingCredentials)) => tr("Sign in again"),
        (_, Some(Failure::Network)) => tr("Network issue"),
        (_, Some(Failure::RateLimited)) => tr("Limited"),
        _ => tr("Refresh failed"),
    }
}

/// What went wrong, in a sentence.
fn message(provider: Provider, reading: &Reading) -> String {
    let said = match (provider, reading.failure) {
        (Provider::Claude, Some(Failure::StaleToken)) => {
            tr("Claude usage updates the next time Claude runs.")
        }
        (Provider::Claude, Some(Failure::Network)) => {
            tr("Claude usage could not be refreshed because the network request failed.")
        }
        (Provider::Claude, Some(Failure::MissingCredentials))
            if reading.status == Status::Error =>
        {
            tr("This account needs you to sign in again.")
        }
        (
            Provider::Claude,
            Some(
                Failure::Server
                | Failure::Parse
                | Failure::UsageUnavailable
                | Failure::CliUnavailable,
            ),
        ) if reading.status == Status::Error => tr("Claude usage is unavailable right now."),
        (Provider::Claude, Some(Failure::RateLimited)) => {
            tr("Claude usage is rate limited right now.")
        }
        _ => match &reading.error {
            Some(error) => return known(error),
            None => tr("Unable to fetch usage"),
        },
    };
    said.to_owned()
}

/// The texts that the reading itself has, in the chosen language; what a service said stays as it is.
fn known(error: &str) -> String {
    [
        tr("No subscription plan — API key billing"),
        tr("Codex not signed in"),
        tr("Codex CLI not found"),
        tr("Claude usage is unavailable."),
        tr("Sign in again to use this account."),
        tr("Claude usage updates the next time Claude runs."),
        tr("Kimi session expired — run kimi on the computer running orcxide, then retry usage."),
        tr("Grok sign-in expired — run grok on the computer running orcxide; sign in if prompted. No chat message is needed."),
        tr("Grok usage is not available yet for Grok Build 2.0 sign-ins"),
    ]
    .iter()
    .zip([
        "No subscription plan — API key billing",
        "Codex not signed in",
        "Codex CLI not found",
        "Claude usage is unavailable.",
        "Sign in again to use this account.",
        "Claude usage updates the next time Claude runs.",
        "Kimi session expired — run kimi on the computer running orcxide, then retry usage.",
        "Grok sign-in expired — run grok on the computer running orcxide; sign in if prompted. No chat message is needed.",
        "Grok usage is not available yet for Grok Build 2.0 sign-ins",
    ])
    .find(|(_, english)| *english == error)
    .map_or_else(|| error.to_owned(), |(said, _)| (*said).to_owned())
}

/// Not set up or unavailable is no failure to be flagged.
fn is_notice(provider: Provider, reading: &Reading) -> bool {
    provider == Provider::Claude
        && matches!(
            reading.failure,
            Some(Failure::CliUnavailable | Failure::UsageUnavailable)
        )
}

/// A bar of which `percent` is filled.
fn bar(percent: u32, fill: Hsla, track: Hsla) -> Div {
    let width = u16::try_from(percent.min(100)).map_or(1.0, |p| f32::from(p) / 100.0);
    div()
        .h(px(6.))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(track)
        .child(div().h_full().w(relative(width)).rounded_full().bg(fill))
}

/// The color of the use of a window, whichever number is shown.
fn health(used: f64, cx: &App) -> Hsla {
    if used.round() >= 90.0 {
        cx.theme().danger
    } else if used.round() >= 80.0 {
        cx.theme().warning
    } else {
        cx.theme().success
    }
}

impl Workbench {
    fn usage_chip(&self, provider: Provider, cx: &Context<Self>) -> Stateful<Div> {
        let account = self.rates.account(provider, None);
        let reading = account.and_then(|a| a.reading.as_ref());
        let now = now();
        let muted = cx.theme().muted_foreground;
        let tip = reading
            .filter(|r| r.error.is_some() || r.failure.is_some())
            .map(|r| message(provider, r));
        let chip = div()
            .id(("status-usage", provider as u64))
            .debug_selector(move || format!("usage-{}", provider.id()))
            .flex()
            .items_center()
            .gap_1p5()
            .px_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|this| this.bg(cx.theme().muted))
            .child(div().font_weight(FontWeight::MEDIUM).child(provider.name()))
            .when_some(tip, |chip, tip| {
                chip.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_usage(provider, window, cx);
            }));
        let Some(reading) = reading else {
            return chip.child("···");
        };
        let windows = in_status_bar(reading, now);
        if windows.is_empty() {
            return match reading.status {
                Status::Error if is_notice(provider, reading) => chip.child("--"),
                // Waiting for the agent is nothing to flag.
                Status::Error if reading.failure == Some(Failure::StaleToken) => {
                    chip.child(label(provider, reading.failure))
                }
                Status::Error => chip
                    .child(Icon::new(IconName::TriangleAlert).size_3())
                    .child(label(provider, reading.failure)),
                Status::Ok | Status::Unavailable => chip.child("--"),
            };
        }
        let tightest = windows
            .iter()
            .map(|(_, limit)| limit.used_percent)
            .fold(0.0, f64::max);
        let percentage = self.rates.shown.percentage;
        let calm = reading.failure == Some(Failure::StaleToken)
            && now.saturating_sub(reading.updated) <= CALM_FOR;
        let stale = reading.status == Status::Error && !is_notice(provider, reading) && !calm;
        chip.child(bar(shown(tightest, percentage), muted, muted.opacity(0.25)).w(px(48.)))
            .children(windows.iter().enumerate().flat_map(|(at, (span, limit))| {
                let text = format!(
                    "{}% {}",
                    shown(limit.used_percent, percentage),
                    short_name(*span, limit, now)
                );
                [(at > 0).then(|| "·".to_owned()), Some(text)]
                    .into_iter()
                    .flatten()
                    .map(|text| div().child(text))
            }))
            .children(stale.then(|| Icon::new(IconName::TriangleAlert).size_3()))
    }

    /// The menu of the status bar: which of the installed agents' usage is shown in it.
    pub(in crate::workbench) fn usage_menu(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let workbench = cx.entity().downgrade();
        let items: Vec<(Provider, bool)> = Provider::ALL
            .into_iter()
            .filter(|&p| self.rates.installed(p))
            .map(|p| (p, p.chosen(self.rates.shown)))
            .collect();
        let others = [
            (
                "Remote Hosts",
                "appearance.status_bar_ssh",
                !self.prefs.hidden.status_ssh,
            ),
            (
                "Resource Manager",
                "appearance.status_bar_resources",
                !self.prefs.hidden.status_resources,
            ),
            (
                "Ports",
                "appearance.status_bar_ports",
                !self.prefs.hidden.status_ports,
            ),
            (
                "Git Blame",
                "editor.status_bar_blame",
                self.editing.config.status_bar_blame,
            ),
        ];
        move |mut menu, _, _| {
            for &(provider, shown) in &items {
                let workbench = workbench.clone();
                let label = match provider {
                    Provider::Claude => tr("Claude Usage"),
                    Provider::Codex => tr("Codex Usage"),
                    Provider::Kimi => tr("Kimi Usage"),
                    Provider::Grok => tr("Grok Usage"),
                };
                let item = PopupMenuItem::new(label).checked(shown);
                menu = menu.item(item.on_click(move |_, window, cx| {
                    // The window may be gone by then.
                    let _ = workbench.update(cx, |this, cx| {
                        this.put_setting(provider.setting(), Some((!shown).into()), window, cx);
                    });
                }));
            }
            for &(label, key, shown) in &others {
                let workbench = workbench.clone();
                let item = PopupMenuItem::new(tr(label)).checked(shown);
                menu = menu.item(item.on_click(move |_, window, cx| {
                    // The window may be gone by then.
                    let _ = workbench.update(cx, |this, cx| {
                        this.put_setting(key, Some((!shown).into()), window, cx);
                    });
                }));
            }
            menu
        }
    }

    /// The figures at the left of the status bar; nothing when no provider has a place.
    pub(in crate::workbench) fn usage_chips(&self, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        Provider::ALL
            .into_iter()
            .filter(|&p| self.rates.visible(p, self.has_accounts(p)))
            .map(|provider| self.usage_chip(provider, cx))
            .collect()
    }

    pub(in crate::workbench) fn open_usage(
        &mut self,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rates.open = Some(provider);
        self.rates.of_chat = None;
        self.usage_focus.focus(window, cx);
        self.refresh_usage(provider, false, window, cx);
        cx.notify();
    }

    /// `/usage` of a chat of Claude Code or Codex shows the account that the chat uses, as Orca does; false when this
    /// is another agent or one of a host, which is then told the command.
    pub(in crate::workbench) fn open_chat_usage(
        &mut self,
        agent: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (kind, account) = agent
            .split_once(':')
            .map_or((agent, None), |(kind, account)| (kind, Some(account)));
        let provider = match kind {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            _ => return false,
        };
        if self.rates.source.is_none() {
            return false;
        }
        let account = account.map(str::to_owned);
        let folder = self
            .account_folders(provider)
            .into_iter()
            .find(|(name, _)| *name == account);
        let Some((name, _)) = folder else {
            return false;
        };
        self.open_usage(provider, window, cx);
        self.rates.of_chat = Some(ChatAccount { name });
        true
    }

    fn close_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rates.open = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn extra_section(&self, provider: Provider, extra: &Extra, cx: &Context<Self>) -> Option<Div> {
        let muted = cx.theme().muted_foreground;
        let title = match provider {
            Provider::Claude => tr("Usage credits"),
            _ => tr("Credits"),
        };
        let section = |title: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
        };
        let Some(currency) = &extra.currency else {
            let balance = extra.balance.unwrap_or_default();
            let said = if extra.unlimited {
                tr("Unlimited").to_owned()
            } else {
                trf("{} credits available", &[&format!("{balance:.0}")])
            };
            return Some(section(title).child(div().text_color(muted).child(said)));
        };
        let balance = extra.balance.map(|b| money(b, currency));
        match (extra.spent, extra.limit) {
            (Some(spent), Some(limit)) => {
                let used = extra.spent_percent.unwrap_or_default();
                let percentage = self.rates.shown.percentage;
                // Spending is no allowance: it is only warned of near its cap.
                let fill = if used >= 80.0 {
                    health(used, cx)
                } else {
                    muted.opacity(0.4)
                };
                Some(
                    section(title)
                        .child(bar(shown(used, percentage), fill, cx.theme().muted).w_full())
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_color(muted)
                                .child(format!(
                                    "{} / {}",
                                    money(spent, currency),
                                    money(limit, currency)
                                ))
                                .child(percent_said(used, percentage)),
                        )
                        .children(
                            balance
                                .map(|b| div().text_color(muted).child(trf("Balance {}", &[&b]))),
                        ),
                )
            }
            (Some(spent), None) if balance.is_none() => Some(
                section(tr("Monthly")).child(div().text_color(muted).child(money(spent, currency))),
            ),
            _ => {
                let said = balance
                    .map(|b| trf("{} available", &[&b]))
                    .or_else(|| extra.limit.map(|l| trf("Limit {}", &[&money(l, currency)])))?;
                Some(section(title).child(div().text_color(muted).child(said)))
            }
        }
    }

    fn window_sections(&self, reading: &Reading, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        let now = now();
        let percentage = self.rates.shown.percentage;
        [
            (Span::Session, reading.session),
            (Span::Weekly, reading.weekly),
            (Span::Fable, reading.fable),
            (Span::Monthly, reading.monthly),
        ]
        .into_iter()
        .filter_map(|(span, limit)| Some((span, limit?)))
        .map(|(span, limit)| {
            let resets = limit.resets.map(|at| {
                if at <= now {
                    format!(" · {}", tr("resets now"))
                } else {
                    format!(" · {}", trf("resets in {}", &[&duration(at - now)]))
                }
            });
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(long_name(span, &limit)),
                                )
                                .children(resets.map(|r| div().text_color(muted).child(r))),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{}%", shown(limit.used_percent, percentage))),
                        ),
                )
                .child(
                    bar(
                        shown(limit.used_percent, percentage),
                        health(limit.used_percent, cx),
                        cx.theme().muted,
                    )
                    .w_full(),
                )
        })
        .collect()
    }

    /// What one account of `provider` was answered.
    fn account_part(
        &self,
        provider: Provider,
        name: Option<&str>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let account = self.rates.account(provider, name);
        let Some(reading) = account.and_then(|a| a.reading.as_ref()) else {
            return vec![
                div()
                    .text_color(muted)
                    .child(tr("No data available"))
                    .into_any_element(),
            ];
        };
        let mut parts: Vec<AnyElement> = self
            .window_sections(reading, cx)
            .into_iter()
            .map(IntoElement::into_any_element)
            .collect();
        if let Some(extra) = &reading.extra {
            parts.extend(
                self.extra_section(provider, extra, cx)
                    .map(IntoElement::into_any_element),
            );
        }
        if reading.status != Status::Ok {
            let stale = reading.has_data();
            let title = if stale {
                Some(tr("Refresh failed — showing cached data"))
            } else {
                (reading.status == Status::Error).then(|| label(provider, reading.failure))
            };
            parts.push(
                div()
                    .debug_selector(|| "usage-problem".to_owned())
                    .flex()
                    .flex_col()
                    .text_color(muted)
                    .children(title.map(|t| div().font_weight(FontWeight::MEDIUM).child(t)))
                    .child(message(provider, reading))
                    .into_any_element(),
            );
        }
        if provider == Provider::Codex {
            parts.extend(self.reset_section(name, cx));
        }
        parts
    }

    fn usage_header(&self, provider: Provider, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let account = self.rates.account(provider, None);
        let reading = account.and_then(|a| a.reading.as_ref());
        let asking = account.is_some_and(|a| a.asking);
        let ago = reading.map(|r| now().saturating_sub(r.updated));
        let updated = match ago {
            None => tr("Not yet updated").to_owned(),
            Some(0..60) => trf("Updated {}", &[tr("just now")]),
            Some(s @ 60..3600) => trf("Updated {}", &[&trf("{}m ago", &[&(s / 60).to_string()])]),
            Some(s) => trf("Updated {}", &[&trf("{}h ago", &[&(s / 3600).to_string()])]),
        };
        let display = match self.rates.shown.percentage {
            Percentage::Used => tr("Used"),
            Percentage::Remaining => tr("Left"),
        };
        let link = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|this| this.bg(cx.theme().muted))
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(provider.name()),
                    )
                    .child(
                        link("usage-display")
                            .child(display)
                            .child(Icon::new(IconName::ArrowUpDown).size_3())
                            .on_click(cx.listener(|this, _, _, cx| this.flip_percentage(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(muted)
                    .child(updated)
                    .child(
                        link("usage-refresh")
                            .child(if asking {
                                div().child(tr("Refreshing…"))
                            } else {
                                div().child(Icon::new(IconName::RefreshCw).size_3())
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.refresh_usage(provider, true, window, cx);
                            })),
                    ),
            )
    }

    /// The card above the status bar, and what closes it.
    pub(in crate::workbench) fn usage_card(&self, cx: &Context<Self>) -> Option<Deferred> {
        // A question is over the window, and the card comes back when it is answered.
        let provider = self.rates.open.filter(|_| self.confirmation.is_none())?;
        let of_chat = self.rates.of_chat.as_ref();
        let others: Vec<AnyElement> = self
            .agents
            .accounts
            .iter()
            .filter(|account| account.agent == provider.id() && of_chat.is_none())
            .map(|account| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(account.name.clone()),
                    )
                    .children(self.account_part(provider, Some(&account.name), cx))
                    .into_any_element()
            })
            .collect();
        let card = div()
            .id("usage-card")
            .debug_selector(|| "usage-card".to_owned())
            .track_focus(&self.usage_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_usage(window, cx);
                }
            }))
            .occlude()
            .absolute()
            .left_2()
            .bottom_7()
            .w(px(440.))
            .max_h(relative(0.8))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_xs()
            .shadow_lg()
            .children(of_chat.map(|_| {
                div()
                    .debug_selector(|| "chat-usage".to_owned())
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Account used by this chat"))
            }))
            .child(self.usage_header(provider, cx))
            .child(div().h(px(1.)).flex_none().bg(cx.theme().border))
            .children(of_chat.and_then(|account| account.name.clone()))
            .children(self.account_part(
                provider,
                of_chat.and_then(|account| account.name.as_deref()),
                cx,
            ))
            .children(others);
        // A press beside the card closes it.
        let around = div()
            .id("usage-around")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_usage(window, cx)),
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

fn percent_said(used: f64, percentage: Percentage) -> String {
    let value = shown(used, percentage).to_string();
    match percentage {
        Percentage::Used => trf("{}% used", &[&value]),
        Percentage::Remaining => trf("{}% left", &[&value]),
    }
}

#[cfg(test)]
mod tests {
    use super::{Percentage, duration, length, shown};

    #[test]
    fn numbers_are_said_as_orca_says_them() {
        assert_eq!(duration(47 * 60 + 5), "47m");
        assert_eq!(duration(3 * 3600 + 54 * 60), "3h 54m");
        assert_eq!(duration(6 * 86400 + 7 * 3600 + 60), "6d 7h");
        assert_eq!(duration(2 * 86400), "2d");
        assert_eq!(
            [300, 10080, 43200].map(length),
            ["5h".to_owned(), "wk".to_owned(), "30d".to_owned()]
        );
        // What is used is rounded before what is left is told.
        assert_eq!(shown(20.5, Percentage::Used), 21);
        assert_eq!(shown(20.5, Percentage::Remaining), 79);
        assert_eq!(shown(120.0, Percentage::Used), 100);
    }
}
