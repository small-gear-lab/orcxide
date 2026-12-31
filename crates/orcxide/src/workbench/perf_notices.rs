// The three warnings, their limits, how often each comes back and their wording follow Orca
// (https://github.com/stablyai/orca), commit 482c3f763:
//   src/shared/diagnostics/perf-notice-signals.ts
//   src/shared/perf-notices/perf-notice-settings.ts
//   src/renderer/src/components/perf-notices/perf-notice-ledger.ts
//   src/renderer/src/components/perf-notices/perf-notice-rules.ts
//   src/renderer/src/components/perf-notices/perf-notice-toast.tsx
//   src/renderer/src/components/perf-notices/use-perf-notices.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A card that warns of a disk that is almost full, of browser tabs that stay loaded unseen, and of chats that take
//! much room.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use jiff::Timestamp;
use orcxide_core::{Places, Roots, disk_space};
use serde::{Deserialize, Serialize};

use super::{Overlay, Workbench};
use crate::config::NotificationsConfig;
use crate::i18n::{tr, trf};

const GIGABYTE: u64 = 1 << 30;
/// Browser tabs that have not been seen for this long, and this many of them, are worth a word.
const UNSEEN_HOURS: u64 = 4;
const UNSEEN_TABS: usize = 10;
const LARGE_HISTORY: u64 = 5 * GIGABYTE;

const DAY: i64 = 24 * 60 * 60;
const WEEK: i64 = 7 * DAY;
/// Nothing but the disk is said this soon after the start.
const LAUNCH_QUIET: Duration = Duration::from_mins(10);
const FIRST_LOOK: Duration = Duration::from_mins(1);
const BETWEEN_LOOKS: Duration = Duration::from_mins(5);
/// The history is measured no more often than this.
const BETWEEN_MEASURES: Duration = Duration::from_hours(24);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Kind {
    DiskAlmostFull,
    HiddenBrowserTabs,
    LargeChatHistory,
}

impl Kind {
    const fn wanted(self, of: &NotificationsConfig) -> bool {
        match self {
            Self::DiskAlmostFull => of.warnings.disk_almost_full,
            Self::HiddenBrowserTabs => of.warnings.hidden_browser_tabs,
            Self::LargeChatHistory => of.warnings.large_chat_history,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Record {
    shown: i64,
    snoozed_until: i64,
}

/// When each warning was said, in seconds, so that it does not come back at once.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Ledger {
    last: Option<i64>,
    records: BTreeMap<Kind, Record>,
    /// Whether the person is still to be told that panes share the space equally; none until it was decided.
    splits_notice: Option<bool>,
}

impl Ledger {
    /// Whether a warning may be said `now`. The disk breaks work at once: it does not wait after the start, and
    /// comes back by the day. The history is said once.
    fn may_show(&self, kind: Kind, now: i64, just_started: bool) -> bool {
        let urgent = kind == Kind::DiskAlmostFull;
        let record = self.records.get(&kind);
        let again = if urgent { DAY } else { WEEK };
        !(kind == Kind::LargeChatHistory && record.is_some())
            && (urgent || !just_started)
            && self.last.is_none_or(|last| now - last >= DAY)
            && record.is_none_or(|r| now >= r.snoozed_until && now - r.shown >= again)
    }

    fn shown(&mut self, kind: Kind, now: i64) {
        self.last = Some(now);
        self.records.entry(kind).or_default().shown = now;
    }

    fn snooze(&mut self, kind: Kind, now: i64) {
        let snooze = if kind == Kind::DiskAlmostFull {
            DAY
        } else {
            WEEK
        };
        self.records.entry(kind).or_default().snoozed_until = now + snooze;
    }
}

/// Under 10 GB, or under 5% on small disks: a large disk with plenty left is never "almost full".
fn almost_full((free, total): (u64, u64)) -> bool {
    total > 0 && free < (10 * GIGABYTE).min(total / 20)
}

/// The room that the files under `folder` take; links are not followed.
fn size_of(folder: &Path) -> u64 {
    let mut left = vec![folder.to_owned()];
    let mut bytes = 0;
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(found) = entry.metadata() else {
                continue;
            };
            if found.is_dir() {
                left.push(entry.path());
            } else {
                bytes += found.len();
            }
        }
    }
    bytes
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Notice {
    Disk { free: u64 },
    HiddenTabs { ids: Vec<String> },
    History { bytes: u64, folder: PathBuf },
}

impl Notice {
    const fn kind(&self) -> Kind {
        match self {
            Self::Disk { .. } => Kind::DiskAlmostFull,
            Self::HiddenTabs { .. } => Kind::HiddenBrowserTabs,
            Self::History { .. } => Kind::LargeChatHistory,
        }
    }
}

/// What was read from the disk for a look.
#[derive(Debug, Default)]
pub(super) struct Found {
    pub(super) disk: Option<(u64, u64)>,
    /// The bytes of the history, and the folder of most of them.
    pub(super) history: Option<(u64, PathBuf)>,
}

#[derive(Default)]
pub(super) struct Notices {
    /// The chats of gone workspaces that were found.
    pub(super) sweep: super::history_sweep::HistorySweep,
    pub(super) hints: super::hints::Hints,
    ledger: Ledger,
    file: Option<PathBuf>,
    pub(super) shown: Option<Notice>,
    /// When each tab of the browser was last seen.
    seen: HashMap<String, Instant>,
    started: Option<Instant>,
    measured: Option<Instant>,
    watching: Option<Task<()>>,
}

impl Notices {
    #[cfg(test)]
    pub(super) const fn splits_notice_pending(&mut self) {
        self.ledger.splits_notice = Some(true);
    }

    /// Take the notice of equal shares, when it is still to be given.
    pub(super) fn take_splits_notice(&mut self) -> bool {
        let pending = self.ledger.splits_notice == Some(true);
        if pending {
            self.ledger.splits_notice = Some(false);
        }
        pending
    }

    /// The tab of the browser goes out of sight now.
    pub(super) fn saw(&mut self, id: String) {
        self.seen.insert(id, Instant::now());
    }
}

impl Workbench {
    /// Look for something to warn of from now on, and keep in `file` what was said.
    pub fn watch_for_notices(&mut self, file: PathBuf, cx: &Context<Self>) {
        self.notices.ledger = fs::read(&file)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        self.notices.file = Some(file);
        self.notices.started = Some(Instant::now());
        self.notices.watching = Some(cx.spawn(async move |this, cx| {
            let mut wait = FIRST_LOOK;
            loop {
                cx.background_executor().timer(wait).await;
                wait = BETWEEN_LOOKS;
                let Ok(looking) = this.update(cx, |this, cx| this.look(cx)) else {
                    break;
                };
                let found = looking.await;
                if this.update(cx, |this, cx| this.offer(found, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn may_say(&self, kind: Kind) -> bool {
        let just_started = (self.notices.started).is_some_and(|at| at.elapsed() < LAUNCH_QUIET);
        let now = Timestamp::now().as_second();
        kind.wanted(&self.notifications) && self.notices.ledger.may_show(kind, now, just_started)
    }

    /// Read what a warning is about, away from the window; nothing is read for one that could not be said.
    fn look(&mut self, cx: &Context<Self>) -> Task<Found> {
        // The disks of the workspaces, and of where new ones are made.
        let places = Places::of_user().map(|places| places.worktrees);
        let worktrees = self.sidebar.worktree_paths();
        let folders: Vec<PathBuf> = places.into_iter().chain(worktrees).collect();
        let disk = self.may_say(Kind::DiskAlmostFull);
        let history = self.may_say(Kind::LargeChatHistory)
            && (self.notices.measured).is_none_or(|at| at.elapsed() >= BETWEEN_MEASURES);
        if history {
            self.notices.measured = Some(Instant::now());
        }
        cx.background_spawn(async move {
            let mut disks = folders.iter().filter_map(|folder| disk_space(folder));
            let roots = history.then(Roots::of_user).flatten();
            Found {
                disk: disk.then(|| disks.find(|&d| almost_full(d))).flatten(),
                history: roots.and_then(|roots| {
                    let sizes = [roots.claude, roots.codex].map(|f| (size_of(&f), f));
                    let bytes = sizes.iter().map(|(bytes, _)| bytes).sum();
                    let folder = sizes.into_iter().max()?.1;
                    Some((bytes, folder))
                }),
            }
        })
    }

    /// Say the first warning that is due; one that is shown stays until it is answered.
    pub(super) fn offer(&mut self, found: Found, cx: &mut Context<Self>) {
        let unseen = self.unseen_tabs();
        // One that was turned off meanwhile is not in the way of the others.
        let wanted = |notice: &Notice| notice.kind().wanted(&self.notifications);
        self.notices.shown = self.notices.shown.take().filter(wanted);
        // Not over the settings, where the person is busy with something else.
        if self.notices.shown.is_some() || self.overlay == Some(Overlay::Settings) {
            return;
        }
        let disk = (found.disk)
            .filter(|&disk| almost_full(disk))
            .map(|(free, _)| Notice::Disk { free });
        let tabs = (unseen.len() >= UNSEEN_TABS).then_some(Notice::HiddenTabs { ids: unseen });
        let history = (found.history)
            .filter(|&(bytes, _)| bytes >= LARGE_HISTORY)
            .map(|(bytes, folder)| Notice::History { bytes, folder });
        let due = [disk, tabs, history]
            .into_iter()
            .flatten()
            .find(|notice| self.may_say(notice.kind()));
        if let Some(notice) = due {
            self.notices
                .ledger
                .shown(notice.kind(), Timestamp::now().as_second());
            self.keep_ledger();
            self.notices.shown = Some(notice);
            cx.notify();
        }
    }

    /// The tabs of the browser that have not been in front for hours.
    fn unseen_tabs(&mut self) -> Vec<String> {
        let now = Instant::now();
        let shown = (self.overlay == Some(Overlay::Browser)).then(|| self.browser.shown.clone());
        let tabs = self.browser.tab_ids();
        let seen = &mut self.notices.seen;
        seen.retain(|id, _| tabs.contains(id));
        if let Some(id) = shown {
            seen.insert(id, now);
        }
        let unseen = Duration::from_hours(UNSEEN_HOURS);
        tabs.into_iter()
            .filter(|id| *id != self.browser.shown)
            .filter(|id| now.duration_since(*seen.entry(id.clone()).or_insert(now)) >= unseen)
            .collect()
    }

    /// Decide once who is told of equal shares: who had projects before knew panes otherwise, as in Orca, which
    /// tells no new profile.
    pub fn splits_notice_for(&mut self, existing: bool) {
        if self.notices.ledger.splits_notice.is_none() {
            self.notices.ledger.splits_notice = Some(existing);
            self.keep_ledger();
        }
    }

    pub(super) fn keep_ledger(&self) {
        let Some(file) = &self.notices.file else {
            return;
        };
        // Without it a warning only comes back sooner.
        let _ = serde_json::to_vec(&self.notices.ledger).map(|text| {
            file.parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(file, text))
        });
    }

    fn close_notice(&mut self, cx: &mut Context<Self>) {
        if let Some(notice) = self.notices.shown.take() {
            let now = Timestamp::now().as_second();
            self.notices.ledger.snooze(notice.kind(), now);
            self.keep_ledger();
            cx.notify();
        }
    }

    fn act_on_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.notices.shown.take() {
            Some(Notice::Disk { .. }) => {
                if self.cleanup.is_none() {
                    self.toggle_cleanup(window, cx);
                }
            }
            Some(Notice::HiddenTabs { ids }) => self.close_browser_tabs(ids, window, cx),
            Some(Notice::History { folder, .. }) => cx.open_with_system(&folder),
            None => {}
        }
        cx.notify();
    }

    fn never_warn_of_hidden_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notices.shown = None;
        self.notifications.warnings.hidden_browser_tabs = false;
        self.put_setting(
            "notifications.warnings.hidden_browser_tabs",
            Some(false.into()),
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn notice_card(&self, cx: &Context<Self>) -> Option<Div> {
        let notice = self.notices.shown.as_ref()?;
        if !notice.kind().wanted(&self.notifications) {
            return None;
        }
        let size = |bytes: u64| format!("{} GB", bytes / GIGABYTE);
        let (title, said, action) = match notice {
            Notice::Disk { free } => (
                tr("Your disk is almost full").to_owned(),
                trf(
                    "Your disk has {} left. Delete workspaces you no longer need to free up space.",
                    &[&size(*free)],
                ),
                tr("Clean up workspaces"),
            ),
            Notice::HiddenTabs { ids } => (
                tr("Save memory from inactive tabs").to_owned(),
                trf(
                    "You have {} tabs you haven't viewed in over {} hours. Close them to free up their memory.",
                    &[&ids.len().to_string(), &UNSEEN_HOURS.to_string()],
                ),
                tr("Close inactive tabs"),
            ),
            Notice::History { bytes, .. } => (
                trf("You have about {} of chats", &[&size(*bytes)]),
                tr("Free up space by removing those you no longer need.").to_owned(),
                tr("Open folder"),
            ),
        };
        let never = matches!(notice, Notice::HiddenTabs { .. }).then(|| {
            Button::new("notice-never")
                .ghost()
                .small()
                .label(tr("Don't show again"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.never_warn_of_hidden_tabs(window, cx);
                }))
        });
        let act = Button::new("notice-act")
            .outline()
            .small()
            .label(action)
            .on_click(cx.listener(|this, _, window, cx| this.act_on_notice(window, cx)));
        Some(
            self.card_of(title, said, cx).child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .children(never)
                    .child(div().debug_selector(|| "notice-act".to_owned()).child(act)),
            ),
        )
    }

    /// The card with its title, what it says and the button that puts it away for now.
    fn card_of(&self, title: String, said: String, cx: &Context<Self>) -> Div {
        // Above the card of a newer version, when both are there.
        let above = self.update_card(cx).is_some();
        let close = Button::new("notice-close")
            .ghost()
            .xsmall()
            .icon(IconName::X)
            .tooltip(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| this.close_notice(cx)));
        div()
            .debug_selector(|| "notice".to_owned())
            .absolute()
            .right_4()
            .bottom(px(if above { 200. } else { 40. }))
            .w(px(320.))
            .occlude()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .shadow_md()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
                    .child(
                        div()
                            .debug_selector(|| "notice-close".to_owned())
                            .child(close),
                    ),
            )
            .child(said)
    }
}

#[cfg(test)]
mod tests;
