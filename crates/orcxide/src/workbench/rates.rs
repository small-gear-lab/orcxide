//! The usage limits of the accounts: when they are asked for, and what was answered.
//!
//! The times and the rules of the status bar are those of Orca (<https://github.com/stablyai/orca>), commit f1b336028,
//! `src/main/rate-limits/service/service-poll-scheduler.ts`, `service-fetch-policy.ts` and, in
//! `src/renderer/src/components/status-bar/`, `composition/status-bar-usage-sections.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

mod format;
pub mod keys;
mod keys_view;
mod others;
mod reset;
mod roster;
pub(super) mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::rate_limits::{
    FRESH_FOR, Failure, POLL_EVERY, Reading, Status, claude, codex, grok, kimi, wait_after,
};
use orcxide_core::{Limit, find_command};

pub use others::Others;

use super::settings::Section;
use super::{Overlay, Workbench};
use crate::config::{UsageAccounts, UsageConfig};

/// How long what was found of the other providers is believed, in seconds.
const LOOK_EVERY: u64 = 60;

/// Who the figures are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Provider {
    Claude,
    Codex,
    Gemini,
    Antigravity,
    OpenCodeGo,
    Kimi,
    MiniMax,
    Grok,
    Cursor,
    Copilot,
    ZCode,
    Muse,
    DeepSeek,
    MistralVibe,
}

impl Provider {
    pub(super) const ALL: [Self; 14] = [
        Self::Claude,
        Self::Codex,
        Self::Gemini,
        Self::Antigravity,
        Self::OpenCodeGo,
        Self::Kimi,
        Self::MiniMax,
        Self::Grok,
        Self::Cursor,
        Self::Copilot,
        Self::ZCode,
        Self::Muse,
        Self::DeepSeek,
        Self::MistralVibe,
    ];

    /// The provider of an agent that keeps accounts apart.
    pub(super) fn of_accounts(agent: &str) -> Option<Self> {
        [Self::Claude, Self::Codex]
            .into_iter()
            .find(|provider| provider.id() == agent)
    }

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Kimi => "kimi",
            Self::Grok => "grok",
            Self::Gemini => "gemini",
            Self::Antigravity => "antigravity",
            Self::OpenCodeGo => "opencode-go",
            Self::MiniMax => "minimax",
            Self::Cursor => "cursor",
            Self::Copilot => "copilot",
            Self::ZCode => "zcode",
            Self::Muse => "muse",
            Self::DeepSeek => "deepseek",
            Self::MistralVibe => "mistral-vibe",
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Kimi => "Kimi",
            Self::Grok => "Grok",
            Self::Gemini => "Gemini",
            Self::Antigravity => "Antigravity",
            Self::OpenCodeGo => "OpenCode Go",
            Self::MiniMax => "MiniMax",
            Self::Cursor => "Cursor",
            Self::Copilot => "Copilot",
            Self::ZCode => "ZCode",
            Self::Muse => "Muse",
            Self::DeepSeek => "DeepSeek",
            Self::MistralVibe => "Mistral Vibe",
        }
    }

    /// Where the settings say whether the status bar has it.
    pub(super) const fn setting(self) -> &'static str {
        match self {
            Self::Claude => "usage.claude",
            Self::Codex => "usage.codex",
            Self::Kimi => "usage.others.kimi",
            Self::Grok => "usage.others.grok",
            Self::Gemini => "usage.others.gemini",
            Self::Antigravity => "usage.others.antigravity",
            Self::OpenCodeGo => "usage.others.opencode_go",
            Self::MiniMax => "usage.others.minimax",
            Self::Cursor => "usage.others.cursor",
            Self::Copilot => "usage.others.copilot",
            Self::ZCode => "usage.others.zcode",
            Self::Muse => "usage.others.muse",
            Self::DeepSeek => "usage.others.deepseek",
            Self::MistralVibe => "usage.others.mistral_vibe",
        }
    }

    /// Whether the settings have it in the status bar.
    const fn chosen(self, usage: UsageConfig) -> bool {
        match self {
            Self::Claude => usage.claude,
            Self::Codex => usage.codex,
            Self::Kimi => usage.others.kimi,
            Self::Grok => usage.others.grok,
            Self::Gemini => usage.others.gemini,
            Self::Antigravity => usage.others.antigravity,
            Self::OpenCodeGo => usage.others.opencode_go,
            Self::MiniMax => usage.others.minimax,
            Self::Cursor => usage.others.cursor,
            Self::Copilot => usage.others.copilot,
            Self::ZCode => usage.others.zcode,
            Self::Muse => usage.others.muse,
            Self::DeepSeek => usage.others.deepseek,
            Self::MistralVibe => usage.others.mistral_vibe,
        }
    }
}

/// What the figures are asked with. A window without it asks nothing.
#[derive(Debug, Clone)]
pub struct Source {
    pub curl: Vec<String>,
    pub codex: Vec<String>,
    /// The agents that are installed: only theirs are shown.
    pub claude_installed: bool,
    pub codex_installed: bool,
    /// The folder of Kimi Code, when it is installed.
    pub kimi: Option<PathBuf>,
    /// The folder of Grok, when it is installed.
    pub grok: Option<PathBuf>,
    /// What the other providers are asked with.
    pub others: Others,
}

impl Source {
    /// The programs of the system.
    pub fn system(path: &OsString) -> Self {
        let home = |program: &str, variable: &str, folder: &str| {
            find_command(program, path)?;
            let set = std::env::var_os(variable).filter(|v| !v.is_empty());
            set.map(PathBuf::from)
                .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(folder)))
        };
        Self {
            kimi: home("kimi", "KIMI_CODE_HOME", ".kimi-code"),
            grok: home("grok", "GROK_HOME", ".grok"),
            curl: vec!["curl".to_owned()],
            codex: vec!["codex".to_owned()],
            claude_installed: find_command("claude", path).is_some(),
            codex_installed: find_command("codex", path).is_some(),
            others: Others {
                home: std::env::var_os("HOME").map(PathBuf::from),
                path: path.clone(),
                gh: vec!["gh".to_owned()],
                secret_tool: vec!["secret-tool".to_owned()],
            },
        }
    }
}

impl Source {
    const fn installed(&self, provider: Provider) -> bool {
        match provider {
            Provider::Claude => self.claude_installed,
            Provider::Codex => self.codex_installed,
            Provider::Kimi => self.kimi.is_some(),
            Provider::Grok => self.grok.is_some(),
            // These are looked for by `others`.
            _ => false,
        }
    }
}

/// An account: the usual one without a name.
type Key = (Provider, Option<String>);

#[derive(Debug, Default)]
pub(super) struct Account {
    pub(super) reading: Option<Reading>,
    /// When it was last asked.
    asked: Option<u64>,
    failures: u32,
    refusals: u32,
    pub(super) asking: bool,
}

impl Account {
    /// Whether it is to be asked by itself now.
    fn due(&self, now: u64) -> bool {
        if self.asking {
            return false;
        }
        let Some(asked) = self.asked else {
            return true;
        };
        let reading = self.reading.as_ref();
        if reading.and_then(|r| r.retry_at).is_some_and(|at| at > now) {
            return false;
        }
        let failed = reading.is_some_and(|r| r.status == Status::Error);
        let wait = if failed {
            wait_after(self.failures)
        } else {
            POLL_EVERY
        };
        now.saturating_sub(asked) >= wait
    }

    fn take(&mut self, fresh: Reading, now: u64) {
        self.asking = false;
        match fresh.status {
            Status::Error => self.failures += 1,
            Status::Ok | Status::Unavailable => self.failures = 0,
        }
        self.refusals = if fresh.failure == Some(Failure::RateLimited) {
            self.refusals + 1
        } else {
            0
        };
        self.reading = Some(fresh.after(self.reading.as_ref(), now));
    }
}

/// The account that a chat uses: the one of the system when it has no name.
pub(super) struct ChatAccount {
    pub(super) name: Option<String>,
}

#[derive(Default)]
pub(super) struct Rates {
    /// The card is that of the account of a chat, not of every account of its provider.
    pub(super) of_chat: Option<ChatAccount>,
    source: Option<Source>,
    pub(super) shown: UsageConfig,
    /// How the settings have the other providers asked.
    keys: UsageAccounts,
    /// Their keys and cookies, as the keyring gave them; where their names are kept; which are kept; why one could
    /// not be read or written; and how many readings were begun.
    secrets: keys::Secrets,
    keys_file: Option<PathBuf>,
    kept_keys: BTreeSet<keys::Secret>,
    key_problems: BTreeMap<keys::Secret, String>,
    keys_reads: u64,
    /// The other providers that have something to be asked with, and when that was looked for.
    found: BTreeSet<Provider>,
    looked: u64,
    accounts: BTreeMap<Key, Account>,
    /// Accounts that reached a limit and are left alone by automatic switching, each as `agent:name`, until when.
    pub(super) cooldowns: BTreeMap<String, u64>,
    resets: BTreeMap<Key, reset::Attempt>,
    /// The provider whose details are open.
    pub(super) open: Option<Provider>,
    /// The card of every provider is open, or is where the details were opened from.
    pub(super) roster: bool,
}

impl Rates {
    pub(super) fn account(&self, provider: Provider, name: Option<&str>) -> Option<&Account> {
        self.accounts.get(&(provider, name.map(str::to_owned)))
    }

    pub(super) fn installed(&self, provider: Provider) -> bool {
        self.found.contains(&provider)
            || self.source.as_ref().is_some_and(|s| s.installed(provider))
    }

    fn look(&mut self) {
        if let Some(source) = &self.source {
            self.found = others::found(&source.others, &self.keys, &self.secrets);
            self.looked = now();
        }
    }

    /// What was answered under other keys or settings says nothing now.
    fn forget_answers(&mut self) {
        self.accounts.retain(|key, _| {
            matches!(
                key.0,
                Provider::Claude | Provider::Codex | Provider::Kimi | Provider::Grok
            )
        });
        self.look();
    }

    /// Whether the provider has a place in the status bar. `added` says that there are accounts beside the usual one.
    pub(super) fn visible(&self, provider: Provider, added: bool) -> bool {
        if self.source.is_none() {
            return false;
        }
        let on = provider.chosen(self.shown);
        let installed = self.installed(provider);
        let reading = self
            .account(provider, None)
            .and_then(|a| a.reading.as_ref());
        on && (added
            || installed && reading.is_none_or(|r| r.status != Status::Unavailable || r.has_data()))
    }

    /// What the status line of an agent told: `key` is the agent, with the account after a colon.
    pub(super) fn told(&mut self, key: &str, limits: &[Limit], now: u64) {
        let (agent, name) = key
            .split_once(':')
            .map_or((key, None), |(agent, name)| (agent, Some(name.to_owned())));
        if agent != Provider::Claude.id() || self.source.is_none() {
            return;
        }
        let account = self.accounts.entry((Provider::Claude, name)).or_default();
        let mut reading = account.reading.clone().unwrap_or_default();
        reading.take_told(limits, now);
        if reading.has_data() {
            account.reading = Some(reading);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UsageState {
    Unknown,
    /// Asking told nothing.
    Failed,
    /// A limit of the session, the week or the month is reached, and nothing pays for more.
    Spent,
    Left,
}

impl UsageState {
    fn of(reading: Option<&Reading>, asking: bool, now: u64) -> Self {
        let Some(reading) = reading else {
            return Self::Unknown;
        };
        let windows = [&reading.session, &reading.weekly, &reading.monthly];
        if windows.iter().all(|w| w.is_none()) {
            return if asking { Self::Unknown } else { Self::Failed };
        }
        let paid = reading
            .extra
            .as_ref()
            .is_some_and(|e| e.enabled && e.balance.is_none_or(|b| b > 0.0));
        let spent = windows.into_iter().flatten().any(|limit| {
            limit.used_percent.round() >= 100.0 && limit.resets.is_none_or(|at| at > now)
        });
        if spent && !paid {
            Self::Spent
        } else {
            Self::Left
        }
    }
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl Rates {
    /// The accounts that are still left alone, to be remembered.
    pub(super) fn cooling_still(&self) -> BTreeMap<String, u64> {
        let now = now();
        let kept = self.cooldowns.iter().filter(|&(_, &until)| until > now);
        kept.map(|(key, &until)| (key.clone(), until)).collect()
    }
}

/// The windows that the status bar has a number for: none that a spent one will outlast.
pub(super) fn in_status_bar(reading: &Reading, now: u64) -> Vec<(Span, Limit)> {
    let has_plan = reading.session.is_some() || reading.weekly.is_some();
    let spent = |limit: &Limit| {
        limit.used_percent.round() >= 100.0 && limit.resets.is_none_or(|at| at > now)
    };
    // Whether `window` starts again while `blocking` still keeps everything waiting.
    let lapses_by = |window: &Limit, blocking: &Limit| match (window.resets, blocking.resets) {
        (Some(at), Some(until)) => at <= until,
        _ => window.minutes <= blocking.minutes,
    };
    let overage = reading
        .extra
        .as_ref()
        .is_some_and(|e| e.enabled && e.balance.is_none_or(|b| b > 0.0));
    let blocking = [&reading.session, &reading.weekly, &reading.monthly]
        .into_iter()
        .flatten()
        .filter(|limit| !overage && spent(limit))
        .fold(None::<&Limit>, |last, limit| match last {
            Some(last) if lapses_by(limit, last) => Some(last),
            _ => Some(limit),
        });
    // A month is shown where there is nothing shorter, or where it is what blocks.
    let monthly = reading
        .monthly
        .filter(|month| !has_plan || blocking == Some(month));
    [
        (Span::Session, reading.session),
        (Span::Weekly, reading.weekly),
        (Span::Fable, reading.fable),
        (Span::Monthly, monthly),
    ]
    .into_iter()
    .filter_map(|(kind, limit)| Some((kind, limit?)))
    .filter(|(_, limit)| blocking.is_none_or(|b| limit == b || !lapses_by(limit, b)))
    .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Span {
    Session,
    Weekly,
    Fable,
    Monthly,
}

impl Workbench {
    /// Where the figures come from; without it nothing is asked.
    pub fn set_usage_source(&mut self, source: Source) {
        self.rates.source = Some(source);
        self.rates.look();
    }

    pub fn set_usage_accounts(&mut self, keys: &UsageAccounts) {
        if *keys == self.rates.keys {
            return;
        }
        self.rates.keys = keys.clone();
        self.rates.forget_answers();
    }

    pub fn set_usage(&mut self, usage: UsageConfig) {
        if usage.claude_checks != self.rates.shown.claude_checks {
            // What was answered under the other choice says nothing now.
            self.rates
                .accounts
                .retain(|key, _| key.0 != Provider::Claude);
        }
        self.rates.shown = usage;
    }

    /// The folder of each account of `provider`, the usual one first.
    pub(super) fn account_folders(&self, provider: Provider) -> Vec<(Option<String>, PathBuf)> {
        let roots = self.session_roots.as_ref();
        let source = self.rates.source.as_ref();
        let usual = match provider {
            Provider::Claude => roots.map(|r| r.claude.clone()),
            Provider::Codex => roots.map(|r| r.codex.clone()),
            Provider::Kimi => source.and_then(|s| s.kimi.clone()),
            Provider::Grok => source.and_then(|s| s.grok.clone()),
            _ => source
                .filter(|_| self.rates.found.contains(&provider))
                .and_then(|s| s.others.home.clone()),
        };
        let usual = usual.into_iter().map(|folder| (None, folder));
        let added = self
            .agents
            .accounts
            .iter()
            .filter(|account| account.agent == provider.id())
            .map(|account| (Some(account.name.clone()), account.directory.clone()));
        usual.chain(added).collect()
    }

    /// The added account that new sessions of `provider` use; the usual sign-in without one.
    pub(super) fn selected_account(&self, provider: Provider) -> Option<&str> {
        let name = self.agents.selected.get(provider.id())?;
        self.agents
            .accounts
            .iter()
            .any(|account| account.agent == provider.id() && account.name == *name)
            .then_some(name.as_str())
    }

    /// When the last of the used up limits of the account `name` of `provider` resets.
    pub(super) fn spent_until(&self, provider: Provider, name: &str) -> Option<u64> {
        let account = self.rates.account(provider, Some(name))?;
        let windows = account.reading.as_ref()?.windows();
        let spent = windows.filter(|limit| limit.used_percent.round() >= 100.0);
        spent.filter_map(|limit| limit.resets).max()
    }

    /// How much is left of the account `name` of `provider`, as far as it was answered.
    pub(super) fn account_usage_state(&self, provider: Provider, name: &str) -> UsageState {
        let account = self.rates.account(provider, Some(name));
        account.map_or(UsageState::Unknown, |a| {
            UsageState::of(a.reading.as_ref(), a.asking, now())
        })
    }

    pub(super) fn has_accounts(&self, provider: Provider) -> bool {
        self.agents
            .accounts
            .iter()
            .any(|account| account.agent == provider.id())
    }

    /// Ask what is due: of the usual and the selected accounts, and of the others while their details are open.
    pub(super) fn poll_usage_limits(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.rates.source.is_none() {
            return;
        }
        let now = now();
        if now.saturating_sub(self.rates.looked) >= LOOK_EVERY {
            self.rates.look();
        }
        let listed =
            self.overlay == Some(Overlay::Settings) && self.settings.section == Section::Accounts;
        for provider in Provider::ALL {
            // One that is hidden is still asked about while its accounts are switched: that goes by its usage.
            if !provider.chosen(self.rates.shown) && !self.switches(provider.id()) {
                continue;
            }
            let selected = self.selected_account(provider).map(str::to_owned);
            for (name, folder) in self.account_folders(provider) {
                if name.is_some()
                    && name != selected
                    && self.rates.open != Some(provider)
                    && !listed
                {
                    continue;
                }
                let key = (provider, name);
                let account = self.rates.accounts.entry(key.clone()).or_default();
                // Nothing is asked behind the back of a user who looks elsewhere, but the first time.
                let watched = window.is_window_active() || account.asked.is_none();
                if watched && account.due(now) {
                    self.ask_usage(key, folder, window, cx);
                }
            }
        }
    }

    /// Ask again for the figures of `provider`: of every account when the user wants it, else of the ones that are
    /// not fresh.
    pub(super) fn refresh_usage(
        &mut self,
        provider: Provider,
        wanted: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let now = now();
        for (name, folder) in self.account_folders(provider) {
            let key = (provider, name);
            let account = self.rates.accounts.entry(key.clone()).or_default();
            let stale = account
                .asked
                .is_none_or(|at| now.saturating_sub(at) >= FRESH_FOR);
            if !account.asking && (wanted || stale && account.due(now)) {
                self.ask_usage(key, folder, window, cx);
            }
        }
    }

    fn ask_usage(&mut self, key: Key, folder: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let Some(source) = self.rates.source.clone() else {
            return;
        };
        let checks = self.rates.shown.claude_checks;
        let keys = self.rates.keys.clone();
        let secrets = self.rates.secrets.clone();
        let account = self.rates.accounts.entry(key.clone()).or_default();
        // Only what the status line tells is shown without the checks.
        if key.0 == Provider::Claude && !checks {
            account.asked = Some(now());
            if !account.reading.as_ref().is_some_and(Reading::has_data) {
                account.reading = Some(Reading {
                    status: Status::Unavailable,
                    failure: Some(Failure::UsageUnavailable),
                    updated: now(),
                    ..Reading::default()
                });
            }
            return;
        }
        account.asking = true;
        account.asked = Some(now());
        let refusals = account.refusals;
        let provider = key.0;
        let added = key.1.is_some();
        let reading = cx.background_spawn(async move {
            let curl: Vec<&str> = source.curl.iter().map(String::as_str).collect();
            let env = |name: &str| std::env::var(name).ok();
            match provider {
                Provider::Claude => claude::read(
                    &claude::Ask {
                        directory: &folder,
                        curl: &curl,
                        env: &env,
                        refusals,
                    },
                    now(),
                ),
                Provider::Codex => {
                    let codex: Vec<&str> = source.codex.iter().map(String::as_str).collect();
                    codex::read(
                        &codex::Ask {
                            codex: &codex,
                            curl: &curl,
                            directory: &folder,
                            added,
                        },
                        now(),
                    )
                }
                Provider::Kimi => kimi::read(
                    &kimi::Ask {
                        directory: &folder,
                        curl: &curl,
                        env: &env,
                        refusals,
                    },
                    now(),
                ),
                Provider::Grok => grok::read(
                    &grok::Ask {
                        directory: &folder,
                        curl: &curl,
                        env: &env,
                        refusals,
                    },
                    now(),
                ),
                _ => others::ask(provider, &source.others, &keys, &secrets, &curl, refusals)
                    .map_or_else(Reading::default, |ask| ask(now())),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let fresh = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let provider = key.0;
                this.rates
                    .accounts
                    .entry(key)
                    .or_default()
                    .take(fresh, now());
                this.switch_spent_account(provider, window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
impl Workbench {
    /// The percentages of the usual account of Claude that were answered.
    pub(super) fn used_of_claude(&self) -> Vec<u32> {
        let account = self.rates.account(Provider::Claude, None);
        let reading = account.and_then(|a| a.reading.as_ref());
        reading.map_or_else(Vec::new, |r| {
            r.windows()
                .filter_map(|l| format!("{:.0}", l.used_percent).parse().ok())
                .collect()
        })
    }

    pub(super) fn used_of_selected_claude(&self) -> Vec<u32> {
        let name = self.selected_account(Provider::Claude);
        let account = self.rates.account(Provider::Claude, name);
        let reading = account.and_then(|a| a.reading.as_ref());
        reading.map_or_else(Vec::new, |r| {
            r.windows()
                .filter_map(|l| format!("{:.0}", l.used_percent).parse().ok())
                .collect()
        })
    }

    pub(super) fn claude_reading(&self) -> String {
        format!("{:?}", self.rates.account(Provider::Claude, None))
    }

    pub(super) const fn percentage(&self) -> crate::config::Percentage {
        self.rates.shown.percentage
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Limit;
    use orcxide_core::rate_limits::{Failure, POLL_EVERY, Reading, Status};

    use super::{Account, Span, in_status_bar};

    fn limit(minutes: u64, used: f64, resets: u64) -> Limit {
        Limit {
            minutes,
            used_percent: used,
            resets: Some(resets),
        }
    }

    #[test]
    fn a_spent_window_hides_those_that_start_again_before_it() {
        let reading = Reading {
            session: Some(limit(300, 20.0, 100)),
            weekly: Some(limit(10080, 100.0, 500)),
            fable: Some(limit(10080, 1.0, 900)),
            monthly: Some(limit(43200, 1.0, 9000)),
            ..Reading::default()
        };
        let kinds: Vec<Span> = in_status_bar(&reading, 0).iter().map(|w| w.0).collect();
        assert_eq!(kinds, [Span::Weekly, Span::Fable]);
        let only_month = Reading {
            monthly: reading.monthly,
            ..Reading::default()
        };
        assert_eq!(in_status_bar(&only_month, 0)[0].0, Span::Monthly);
    }

    #[test]
    fn asking_waits_longer_after_each_failure() {
        let mut account = Account::default();
        assert!(account.due(0));
        account.asked = Some(1000);
        account.take(Reading::default(), 1000);
        assert!(!account.due(1000 + POLL_EVERY - 1));
        assert!(account.due(1000 + POLL_EVERY));
        let failed = Reading {
            status: Status::Error,
            ..Reading::default()
        };
        account.take(failed.clone(), 1000);
        assert!(account.due(1030));
        account.take(failed.clone(), 1000);
        assert!(!account.due(1030));
        let limited = Reading {
            retry_at: Some(9000),
            failure: Some(Failure::RateLimited),
            ..failed
        };
        account.take(limited, 1000);
        assert!(!account.due(8999));
        assert!(account.due(9000));
    }
}
