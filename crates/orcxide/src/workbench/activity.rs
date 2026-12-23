//! What every agent is doing, in one list.

use super::page::nothing;
use crate::i18n::{tr, trf};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::*;
use orcxide_core::{Limit, codex_limits};

use super::{Overlay, Workbench};
use crate::status::Status;

/// An agent in a tab.
struct Entry {
    workspace: usize,
    tab: usize,
    name: String,
    place: Option<PathBuf>,
    status: Status,
    unread: bool,
}

const fn said(status: Status) -> &'static str {
    match status {
        Status::Waiting => "asks for input",
        Status::Failed => "failed",
        Status::Working => "working",
        Status::Done => "done",
        Status::Running => "running",
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Days, hours or minutes, in the two largest that are not nothing.
fn duration(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes}m"),
        (0, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

/// A line for each window of each account. A window that has started again since it was told of is unused.
fn limit_lines(limits: &BTreeMap<String, Vec<Limit>>, now: u64) -> impl Iterator<Item = String> {
    limits.iter().flat_map(move |(key, limits)| {
        limits.iter().map(move |limit| {
            let window = duration(limit.minutes * 60);
            match limit.resets {
                Some(at) if at <= now => trf("{} {}: started again", &[key, &window]),
                Some(at) => trf(
                    "{} {}: {}% used, resets in {}",
                    &[
                        key,
                        &window,
                        &format!("{:.0}", limit.used_percent),
                        &duration(at - now),
                    ],
                ),
                None => trf(
                    "{} {}: {}% used",
                    &[key, &window, &format!("{:.0}", limit.used_percent)],
                ),
            }
        })
    })
}

impl Workbench {
    /// The agents, those that want the user first.
    fn entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries: Vec<Entry> = self
            .workspaces
            .iter()
            .enumerate()
            .flat_map(|(at, workspace)| {
                workspace
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, tab)| {
                        Some(Entry {
                            workspace: at,
                            tab: index,
                            name: self.tab_title(tab, index, cx),
                            place: workspace.path.clone(),
                            status: tab.status?,
                            unread: tab.unread,
                        })
                    })
            })
            .collect();
        entries.sort_by_key(|entry| (std::cmp::Reverse(entry.status), !entry.unread));
        entries
    }

    /// Go to the tab of the agent at this place of the list.
    pub(super) fn open_activity(
        &mut self,
        number: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries(cx).into_iter().nth(number) else {
            return;
        };
        let path = self.workspaces[entry.workspace].path.clone();
        self.show_workspace(path, window, cx);
        self.show_tab(entry.tab, window, cx);
    }

    /// Codex writes its limits into its sessions, which are read when the list is opened.
    pub(super) fn read_codex_limits(&self, window: &Window, cx: &Context<Self>) {
        let places: Vec<(String, PathBuf)> = self
            .session_places()
            .into_iter()
            .map(|(account, roots)| {
                let key =
                    account.map_or_else(|| "codex".to_owned(), |name| format!("codex:{name}"));
                (key, roots.codex)
            })
            .collect();
        let reading = cx.background_spawn(async move {
            places
                .into_iter()
                .map(|(key, codex)| (key, codex_limits(&codex)))
                .filter(|(_, limits)| !limits.is_empty())
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.limits.extend(found);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn activity(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        debug_assert_eq!(self.overlay, Some(Overlay::Activity));
        let rows: Vec<AnyElement> = self
            .entries(cx)
            .into_iter()
            .enumerate()
            .map(|(number, entry)| {
                let place = entry
                    .place
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map_or_default(|name| name.to_string_lossy().into_owned());
                div()
                    .id(("agent", number))
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(crate::look::status_icon(entry.status, cx))
                    .child(tr(said(entry.status)))
                    .child(entry.name)
                    .child(div().opacity(0.7).child(place))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_activity(number, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let sleeping = self.workspaces.iter().flat_map(|w| &w.asleep);
        let idle = rows
            .is_empty()
            .then(|| nothing(tr("Running and finished agents appear here"), cx));
        div()
            .id("activity")
            .track_focus(&self.overlay_focus)
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .text_sm()
            .overflow_y_scroll()
            .child(div().font_weight(FontWeight::BOLD).child(tr("Agents")))
            .children(rows)
            .children(idle)
            .children(
                sleeping.map(|asleep| div().opacity(0.5).child(format!("zz {}", asleep.name))),
            )
            .children((!self.limits.is_empty()).then(|| {
                div()
                    .mt_3()
                    .font_weight(FontWeight::BOLD)
                    .child(tr("Limits"))
            }))
            .children(limit_lines(&self.limits, now()).map(|line| div().child(line)))
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeMap, Limit, limit_lines};

    #[test]
    fn limits_are_said_with_the_time_left() {
        let limit = |resets| Limit {
            minutes: 300,
            used_percent: 40.4,
            resets,
        };
        let limits =
            BTreeMap::from([("claude".to_owned(), vec![limit(Some(7300)), limit(Some(5))])]);
        let lines: Vec<String> = limit_lines(&limits, 100).collect();
        assert_eq!(
            lines,
            [
                "claude 5h 0m: 40% used, resets in 2h 0m",
                "claude 5h 0m: started again"
            ]
        );
    }
}
