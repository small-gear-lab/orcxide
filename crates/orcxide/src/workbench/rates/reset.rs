//! Spending a reset of the limits of a Codex account: asked about first, and tried again under the same name when it
//! did not finish, so that no second reset is spent.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
//! `src/renderer/src/components/status-bar/accounts/{use-codex-reset-action.ts,CodexResetCredits.tsx}` and
//! `src/main/rate-limits/service/codex-reset-credit-use.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::rate_limits::codex::{self, ResetOutcome};
use orcxide_core::rate_limits::{Reading, Status};

use super::{Key, Provider, now};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

const SETTING: &str = "confirmations.codex_reset";

/// What became of the last attempt on an account.
#[derive(Debug, Default)]
pub(super) struct Attempt {
    /// Kept until the service answered, so that trying again asks for the same reset.
    key: Option<String>,
    busy: bool,
    failure: Option<String>,
    said: Option<&'static str>,
}

const fn said(outcome: ResetOutcome) -> &'static str {
    match outcome {
        ResetOutcome::Reset => "Codex limits were reset.",
        ResetOutcome::NothingToReset => "Nothing to reset right now.",
        ResetOutcome::NoCredit => "No Codex reset credit is left on this account.",
        ResetOutcome::AlreadyRedeemed => "That reset credit was already used.",
    }
}

/// Whether the figures already show a reset.
fn shows_the_reset(fresh: &Reading, before: Option<&Reading>) -> bool {
    if fresh.status != Status::Ok {
        return false;
    }
    let windows = |r: &Reading| [r.session, r.weekly];
    let before = before.map_or_default(windows);
    windows(fresh).into_iter().zip(before).any(|(new, old)| {
        new.is_some_and(|new| old.is_none_or(|old| new.used_percent < old.used_percent))
    })
}

impl Workbench {
    fn ask_reset(
        &mut self,
        key: Key,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let failed = self
            .rates
            .resets
            .get(&key)
            .is_some_and(|a| a.failure.is_some());
        // A second try of the same reset was agreed to already.
        if failed || !self.prefs.confirmations.codex_reset {
            self.spend_reset(key, folder, window, cx);
            return;
        }
        let line = key.1.as_ref().map_or_else(
            || {
                tr("This uses one Codex rate-limit reset credit for the active account and resets its current usage limit immediately.")
                    .to_owned()
            },
            |account| {
                trf(
                    "This uses one Codex rate-limit reset credit for {} and resets its current usage limit immediately.",
                    &[account],
                )
            },
        );
        let spend = Choice::new(
            "codex-reset-confirm",
            "Use reset",
            false,
            move |this, window, cx| {
                this.spend_reset(key.clone(), folder.clone(), window, cx);
            },
        );
        let title = tr("Reset Codex limit?").to_owned();
        let ticket = self.next_id();
        let confirmation =
            Confirmation::new(title, vec![Line::Text(line)], vec![spend], ticket, cx)
                .skippable(SETTING);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn spend_reset(&mut self, key: Key, folder: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let Some(source) = self.rates.source.clone() else {
            return;
        };
        let before = self.rates.account(Provider::Codex, key.1.as_deref());
        let before = before.and_then(|a| a.reading.clone());
        let attempt = self.rates.resets.entry(key.clone()).or_default();
        if attempt.busy {
            return;
        }
        let name = attempt.key.clone().or_else(|| {
            let made = std::fs::read_to_string("/proc/sys/kernel/random/uuid").ok()?;
            Some(made.trim().to_owned())
        });
        let Some(name) = name else {
            return;
        };
        *attempt = Attempt {
            key: Some(name.clone()),
            busy: true,
            ..Attempt::default()
        };
        let added = key.1.is_some();
        let done = cx.background_spawn(async move {
            let codex: Vec<&str> = source.codex.iter().map(String::as_str).collect();
            let curl: Vec<&str> = source.curl.iter().map(String::as_str).collect();
            let ask = codex::Ask {
                codex: &codex,
                curl: &curl,
                directory: &folder,
                added,
            };
            let outcome = codex::reset(&ask, &name);
            let mut fresh = codex::read(&ask, now());
            // The figures can lag behind the reset for a moment.
            for _ in 0..3 {
                if outcome != Ok(ResetOutcome::Reset) || shows_the_reset(&fresh, before.as_ref()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
                fresh = codex::read(&ask, now());
            }
            (outcome, fresh)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (outcome, fresh) = done.await;
            let _ = this.update(cx, |this, cx| {
                let account = this.rates.accounts.entry(key.clone()).or_default();
                account.asked = Some(now());
                account.take(fresh, now());
                let attempt = this.rates.resets.entry(key).or_default();
                attempt.busy = false;
                match outcome {
                    Ok(outcome) => {
                        attempt.key = None;
                        attempt.said = Some(said(outcome));
                    }
                    Err(error) => attempt.failure = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// How many resets an account of Codex holds, when the first lapses, and the button that spends one.
    pub(super) fn reset_section(
        &self,
        name: Option<&str>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let key: Key = (Provider::Codex, name.map(str::to_owned));
        let reading = self
            .rates
            .account(Provider::Codex, name)?
            .reading
            .as_ref()?;
        let attempt = self.rates.resets.get(&key);
        let count = reading.reset_credits.unwrap_or_default();
        let busy = attempt.is_some_and(|a| a.busy);
        let failure = attempt.and_then(|a| a.failure.clone());
        let notice = attempt.and_then(|a| a.said);
        if count == 0 && !busy && notice.is_none() && failure.is_none() {
            return None;
        }
        let folder = self
            .account_folders(Provider::Codex)
            .into_iter()
            .find(|(of, _)| of.as_deref() == name)?
            .1;
        let available = if count == 1 {
            trf("{} reset available", &["1"])
        } else {
            trf("{} resets available", &[&count.to_string()])
        };
        let lapses = reading.reset_expires.filter(|_| count > 0).map(|at| {
            match (at.saturating_sub(now()), count > 1) {
                (0, true) => tr("Next expires now").to_owned(),
                (0, false) => tr("Expires now").to_owned(),
                (left, true) => trf("Next expires in {}", &[&super::view::duration(left)]),
                (left, false) => trf("Expires in {}", &[&super::view::duration(left)]),
            }
        });
        let label = if busy {
            tr("Using reset…")
        } else if failure.is_some() {
            tr("Retry")
        } else {
            tr("Use reset")
        };
        let tip = if failure.is_some() {
            tr("Reset didn't finish. Retry won't use a second reset").to_owned()
        } else if count == 1 {
            trf("Uses 1 of {} reset", &["1"])
        } else {
            trf("Uses 1 of {} resets", &[&count.to_string()])
        };
        let spend = (count > 0 || busy || failure.is_some()).then(|| {
            let id = SharedString::from(format!("codex-reset-{}", name.unwrap_or_default()));
            button(id, label, false, cx)
                .debug_selector(|| "codex-reset".to_owned())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when(!busy, |this| {
                    this.on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_reset(key.clone(), folder.clone(), window, cx);
                    }))
                })
        });
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_color(muted).child(available).children(lapses))
                        .children(spend),
                )
                .children(notice.map(|n| div().child(tr(n))))
                .children(failure.map(|f| div().text_color(cx.theme().danger).child(f)))
                .into_any_element(),
        )
    }
}
