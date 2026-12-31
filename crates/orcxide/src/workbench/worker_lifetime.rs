// The banner across a temporary worker's pane and "Allow Auto-Close" of the tab's menu follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/terminal-pane/worker-lifetime/worker-auto-close-banner.tsx
//   src/renderer/src/components/tab-bar/terminal-tabs/use-allow-auto-close.ts
//   src/shared/orchestration/workers/worker-auto-close.ts
// The strip of a terminal that closes with a worker follows, at commit f1b33602821c:
//   src/renderer/src/components/terminal-pane/worker-lifetime/BoundWorkerTitle.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! When the worker in a pane closes by itself, said across the pane, with what keeps it open.

use std::collections::BTreeMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

use super::{Tab, Workbench};
use crate::backend::Backend;
use crate::cli::Lifetime;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::status::Status;

/// How long after a worker finishes it is closed.
const GRACE_MINUTES: i64 = 2;

/// `m:ss` until `closes_at`, never below 0:00.
fn countdown(closes_at: i64, now: i64) -> String {
    let seconds = (closes_at - now).max(0);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// `m:ss` until `closes_at`, from now.
fn left(closes_at: i64) -> String {
    countdown(closes_at, jiff::Timestamp::now().as_second())
}

impl Workbench {
    /// Read again which terminals close by themselves. The countdowns are drawn again while there is one.
    pub(super) fn read_lifetimes(&mut self, cx: &mut Context<Self>) {
        let read: BTreeMap<u64, Lifetime> = match (&self.backend, &self.bots.automations) {
            (Backend::Daemon(client), Some(store)) => crate::cli::lifetimes(store, &client.since)
                .into_iter()
                .collect(),
            _ => BTreeMap::new(),
        };
        let ticking = read.values().any(|l| {
            matches!(
                l,
                Lifetime::Closes(Some(_))
                    | Lifetime::Bound {
                        closes: Some(_),
                        ..
                    }
            )
        });
        if ticking || read != self.sidebar.lifetimes {
            self.sidebar.lifetimes = read;
            cx.notify();
        }
    }

    /// What becomes of the worker in `pane`, when it is one that was started to be closed again.
    fn lifetime_of(&self, pane: Id) -> Option<(u64, Lifetime)> {
        let session = self.panes.get(&pane)?.session?;
        let lifetime = *self.sidebar.lifetimes.get(&session)?;
        // Nothing closes by itself while the setting is off.
        (lifetime == Lifetime::Kept || self.prefs.orchestration.auto_release)
            .then_some((session, lifetime))
    }

    /// Across the pane of a temporary worker, or of a terminal that closes with one: when it closes, and Keep open.
    pub(super) fn worker_banner(&self, pane: Id, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let (said, own) = match self.lifetime_of(pane)?.1 {
            Lifetime::Kept => return None,
            Lifetime::Closes(at) => {
                let said = at.map_or_else(
                    || {
                        trf(
                            "Closes {} min after finishing",
                            &[&GRACE_MINUTES.to_string()],
                        )
                    },
                    |at| trf("Finished · closes in {}", &[&left(at)]),
                );
                (div().min_w_0().truncate().child(said), true)
            }
            Lifetime::Bound { worker, closes } => {
                (self.closes_with(pane, worker, closes, cx), false)
            }
        };
        let badge = own.then(|| {
            div()
                .id(("worker-badge", pane))
                .px_1()
                .rounded_sm()
                .bg(cx.theme().muted)
                .tooltip(|window, cx| Tooltip::new(tr("Orchestration worker")).build(window, cx))
                .child(tr("Worker"))
        });
        Some(
            div()
                .id(("worker-banner", pane))
                .debug_selector(|| "worker-banner".to_owned())
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .text_xs()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_color(cx.theme().muted_foreground)
                .children(badge)
                .child(
                    Button::new(("keep-worker", pane))
                        .debug_selector(|| "keep-worker".to_owned())
                        .ghost()
                        .xsmall()
                        .label(tr("Keep open"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.keep_worker(pane, true, cx);
                        })),
                )
                .child(said),
        )
    }

    /// "Closes with …", with the name of the worker's tab as a link to it while a tab has it.
    fn closes_with(&self, pane: Id, worker: u64, closes: Option<i64>, cx: &Context<Self>) -> Div {
        const NAME: &str = "\u{0}";
        let said = closes.map_or_else(
            || trf("Closes with {}", &[NAME]),
            |at| trf("{} finished · closes in {}", &[NAME, &left(at)]),
        );
        let (before, after) = said.split_once(NAME).unwrap_or((&said, ""));
        // The mark of the worker's agent, while a tab has it.
        let agent = self.pane_of_session(worker).and_then(|(at, index, _)| {
            let tab = &self.workspaces[at].tabs[index];
            tab.agent.as_deref()
        });
        let mark = agent.map(|agent| super::bot_tree::agent_mark("bound", agent));
        let name = if self.pane_of_session(worker).is_some() {
            Button::new(("bound-worker", pane))
                .debug_selector(|| "bound-worker".to_owned())
                .link()
                .xsmall()
                .label(self.name_of_session(worker, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_session(worker, window, cx);
                }))
                .into_any_element()
        } else {
            div().child(tr("its worker")).into_any_element()
        };
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_none().child(before.trim_end().to_owned()))
            .children(mark)
            .child(name)
            .child(div().flex_none().child(after.trim_start().to_owned()))
    }

    /// Keep the worker of `pane` open, or let it close by itself again.
    fn keep_worker(&mut self, pane: Id, keep: bool, cx: &mut Context<Self>) {
        let Some(found) = self.panes.get(&pane) else {
            return;
        };
        let in_turn = matches!(found.status, Some(Status::Working | Status::Waiting));
        let (Some(session), Backend::Daemon(client), Some(store)) =
            (found.session, &self.backend, &self.bots.automations)
        else {
            return;
        };
        if let Err(problem) = crate::cli::keep_worker(store, &client.since, session, keep, in_turn)
        {
            self.sidebar.report(problem);
        }
        self.read_lifetimes(cx);
        cx.notify();
    }

    /// Whether the tab holds a worker that the user kept open.
    pub(super) fn holds_kept_worker(&self, tab: &Tab) -> bool {
        let panes = tab.layout.panes().into_iter();
        panes
            .filter_map(|pane| self.lifetime_of(pane))
            .any(|(_, lifetime)| lifetime == Lifetime::Kept)
    }

    /// Let the workers that the user kept open in the tab `id` close by themselves again.
    pub(super) fn allow_auto_close(&mut self, id: Id, _: &mut Window, cx: &mut Context<Self>) {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let Some(panes) = tabs.find(|t| t.id == id).map(|t| t.layout.panes()) else {
            return;
        };
        for pane in panes {
            if matches!(self.lifetime_of(pane), Some((_, Lifetime::Kept))) {
                self.keep_worker(pane, false, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::countdown;

    #[test]
    fn the_countdown_is_in_minutes_and_seconds() {
        assert_eq!(countdown(220, 100), "2:00");
        assert_eq!(countdown(105, 100), "0:05");
        assert_eq!(countdown(90, 100), "0:00");
    }
}
