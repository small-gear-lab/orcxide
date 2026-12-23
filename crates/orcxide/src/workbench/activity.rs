//! What every agent is doing, in one list.

use std::path::PathBuf;

use gpui_kit::*;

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
                    .child(format!("{} {}", entry.status.mark(), said(entry.status)))
                    .child(entry.name)
                    .child(div().opacity(0.7).child(place))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_activity(number, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let sleeping = self.workspaces.iter().flat_map(|w| &w.asleep);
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
            .child(div().font_weight(FontWeight::BOLD).child("Agents"))
            .children(rows)
            .children(
                sleeping.map(|asleep| div().opacity(0.5).child(format!("zz {}", asleep.name))),
            )
    }
}
