// The columns of the list of Jira and its order follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/task-page/jira/listing/jira-list-columns.ts
//   src/renderer/src/components/task-page/jira/listing/jira-list-columns-menu.tsx
//   src/renderer/src/components/task-page/jira/listing/jira-issue-sorter.ts
//   src/renderer/src/components/task-page/jira/listing/task-page-jira-sort-controls.tsx
// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

//! What the rows of Jira show besides the key and the title, and what they are sorted by.

use std::cmp::Ordering;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use crate::github::trackers::Ticket;
use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::review::activity;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::workbench) enum ListColumn {
    Key,
    Title,
    Status,
    Priority,
    Assignee,
    Parent,
    Sprint,
    Points,
    Estimate,
    Remaining,
    Updated,
}

const COLUMNS: [ListColumn; 11] = [
    ListColumn::Key,
    ListColumn::Title,
    ListColumn::Status,
    ListColumn::Priority,
    ListColumn::Assignee,
    ListColumn::Parent,
    ListColumn::Sprint,
    ListColumn::Points,
    ListColumn::Estimate,
    ListColumn::Remaining,
    ListColumn::Updated,
];

impl ListColumn {
    /// What it is kept by, which is what Orca calls it.
    const fn id(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Title => "title",
            Self::Status => "status",
            Self::Priority => "priority",
            Self::Assignee => "assignee",
            Self::Parent => "parent",
            Self::Sprint => "sprint",
            Self::Points => "storyPoints",
            Self::Estimate => "originalEstimate",
            Self::Remaining => "remainingEstimate",
            Self::Updated => "updated",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Key => tr("Key"),
            Self::Title => tr("Issue"),
            Self::Status => tr("Status"),
            Self::Priority => tr("Priority"),
            Self::Assignee => tr("Assignee"),
            Self::Parent => tr("Parent"),
            Self::Sprint => tr("Sprint"),
            Self::Points => tr("Points"),
            Self::Estimate => tr("Estimate"),
            Self::Remaining => tr("Remaining"),
            Self::Updated => tr("Updated"),
        }
    }

    /// The width in pixels; the title takes the rest.
    pub(in crate::workbench) const fn width(self) -> f32 {
        match self {
            Self::Key => 96.,
            Self::Title => 180.,
            Self::Status => 132.,
            Self::Priority | Self::Assignee => 120.,
            Self::Parent => 150.,
            Self::Sprint => 110.,
            Self::Points => 60.,
            Self::Estimate | Self::Remaining => 88.,
            Self::Updated => 80.,
        }
    }

    /// Whether it is of a field that each site has under a name of its own.
    pub(super) const fn is_agile(self) -> bool {
        matches!(self, Self::Sprint | Self::Points)
    }

    /// The key and the title are always shown, and are not offered.
    const fn locked(self) -> bool {
        matches!(self, Self::Key | Self::Title)
    }
}

const SHOWN_AT_FIRST: [ListColumn; 6] = [
    ListColumn::Key,
    ListColumn::Title,
    ListColumn::Status,
    ListColumn::Priority,
    ListColumn::Assignee,
    ListColumn::Updated,
];

/// The columns that are shown, of those that were kept.
pub(in crate::workbench) fn shown(kept: Option<&[String]>) -> Vec<ListColumn> {
    COLUMNS
        .into_iter()
        .filter(|column| {
            kept.map_or_else(
                || SHOWN_AT_FIRST.contains(column),
                |kept| column.locked() || kept.iter().any(|id| id == column.id()),
            )
        })
        .collect()
}

/// Sites name the same steps of priority differently.
fn weight(priority: &str) -> u8 {
    match priority.to_lowercase().as_str() {
        "" => 0,
        "blocker" | "highest" | "critical" => 99,
        "high" | "major" => 75,
        "low" | "minor" => 25,
        "lowest" | "trivial" => 1,
        _ => 50,
    }
}

/// `ENG-2` before `ENG-10`.
fn natural(a: &str, b: &str) -> Ordering {
    let split = |text: &str| -> (String, u64) {
        let words = text.trim_end_matches(|c: char| c.is_ascii_digit());
        let number = text[words.len()..].parse().unwrap_or_default();
        (words.to_lowercase(), number)
    };
    split(a).cmp(&split(b))
}

pub(in crate::workbench) fn compare(by: ListColumn, a: &Ticket, b: &Ticket) -> Ordering {
    let (one, other) = (&a.cells, &b.cells);
    let lower = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
    let points = |text: &str| text.parse::<f64>().unwrap_or(-1.);
    match by {
        ListColumn::Key => natural(&a.key, &b.key),
        ListColumn::Title => lower(&a.title, &b.title),
        // As Orca, which leaves them as Jira answered.
        ListColumn::Status => Ordering::Equal,
        ListColumn::Priority => weight(&one.priority).cmp(&weight(&other.priority)),
        ListColumn::Assignee => lower(&one.assignee, &other.assignee),
        ListColumn::Parent => natural(&one.parent, &other.parent),
        ListColumn::Sprint => natural(&one.sprint, &other.sprint),
        ListColumn::Points => points(&one.points).total_cmp(&points(&other.points)),
        ListColumn::Estimate => one.original.cmp(&other.original),
        ListColumn::Remaining => one.remaining.cmp(&other.remaining),
        // Jira writes them all in one way, which sorts by time within one zone.
        ListColumn::Updated => one.updated.cmp(&other.updated),
    }
}

/// An estimate in hours and minutes, which do not depend on how long the site's day of work is.
fn estimate(seconds: Option<u64>) -> String {
    let Some(seconds) = seconds else {
        return "–".to_owned();
    };
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    match (hours, minutes) {
        (0, 0) if seconds == 0 => "0m".to_owned(),
        (0, 0) => "<1m".to_owned(),
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

fn said(column: ListColumn, ticket: &Ticket) -> String {
    let cells = &ticket.cells;
    let or_dash = |text: &str| {
        if text.is_empty() {
            "–".to_owned()
        } else {
            text.to_owned()
        }
    };
    match column {
        ListColumn::Key => ticket.key.clone(),
        ListColumn::Title => ticket.title.clone(),
        ListColumn::Status => ticket.state.clone(),
        ListColumn::Priority => or_dash(&cells.priority),
        ListColumn::Assignee if cells.assignee.is_empty() => tr("Unassigned").to_owned(),
        ListColumn::Assignee => cells.assignee.clone(),
        ListColumn::Parent => or_dash(&cells.parent),
        ListColumn::Sprint => or_dash(&cells.sprint),
        ListColumn::Points => or_dash(&cells.points),
        ListColumn::Estimate => estimate(cells.original),
        ListColumn::Remaining => estimate(cells.remaining),
        ListColumn::Updated => or_dash(&activity::since(&cells.updated)),
    }
}

/// The cells of a row of Jira, after its key and title.
pub(in crate::workbench) fn cells(columns: &[ListColumn], ticket: &Ticket) -> Vec<Div> {
    columns
        .iter()
        .filter(|column| !column.locked())
        .map(|column| {
            div()
                .flex_none()
                .w(px(column.width()))
                .truncate()
                .child(said(*column, ticket))
        })
        .collect()
}

impl Workbench {
    pub(in crate::workbench) fn jira_columns_shown(&self) -> Vec<ListColumn> {
        shown(self.review.jira.kept.shown.as_deref())
    }

    /// What the rows are sorted by and whether upwards: the last change first, until another is chosen.
    pub(in crate::workbench) fn jira_order(&self) -> (ListColumn, bool) {
        let columns = self.jira_columns_shown();
        match self.review.jira.order {
            Some((column, up)) if columns.contains(&column) => (column, up),
            _ if columns.contains(&ListColumn::Updated) => (ListColumn::Updated, false),
            _ => (ListColumn::Key, false),
        }
    }

    fn sort_jira_by(&mut self, column: ListColumn, cx: &mut Context<Self>) {
        let (by, up) = self.jira_order();
        self.review.jira.order = Some((column, by != column || !up));
        cx.notify();
    }

    fn toggle_jira_column(&mut self, column: ListColumn, window: &Window, cx: &mut Context<Self>) {
        let mut columns = self.jira_columns_shown();
        let on = !columns.contains(&column);
        if on {
            columns.push(column);
        } else {
            columns.retain(|one| *one != column);
        }
        self.review.jira.kept.shown = Some(
            columns
                .iter()
                .map(|column| column.id().to_owned())
                .collect(),
        );
        self.keep_jira(cx);
        // The sprint and the points are asked for only while they are shown.
        if on && matches!(column, ListColumn::Sprint | ListColumn::Points) {
            self.ask_trackers(window, cx);
        }
        cx.notify();
    }

    /// The names of the columns, which sort by a press, and the menu of which are shown.
    pub(in crate::workbench) fn jira_heading(&self, cx: &Context<Self>) -> Div {
        let columns = self.jira_columns_shown();
        let (by, up) = self.jira_order();
        let names = columns.clone().into_iter().map(|column| {
            let arrow = match (column == by, up) {
                (false, _) => "",
                (true, true) => " ↑",
                (true, false) => " ↓",
            };
            let name = div()
                .id(SharedString::from(format!("jira-sort-{}", column.id())))
                .debug_selector(move || format!("jira-sort-{}", column.id()))
                .cursor_pointer()
                .truncate()
                .child(format!("{}{arrow}", column.label()))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_jira_by(column, cx)));
            if column == ListColumn::Title {
                name.flex_1().min_w_0()
            } else {
                name.flex_none().w(px(column.width()))
            }
        });
        let workbench = cx.weak_entity();
        let menu = Button::new("jira-columns")
            .debug_selector(|| "jira-columns".to_owned())
            .label(tr("Columns"))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                COLUMNS.into_iter().filter(|column| !column.locked()).fold(
                    menu.label(tr("Columns")),
                    |menu, column| {
                        let workbench = workbench.clone();
                        menu.item(
                            PopupMenuItem::new(column.label())
                                .checked(columns.contains(&column))
                                .on_click(move |_, window, cx| {
                                    let _ = workbench.update(cx, |this, cx| {
                                        this.toggle_jira_column(column, window, cx);
                                    });
                                }),
                        )
                    },
                )
            });
        // As much room as the actions of a row take, in any language, so that the names stand over their cells.
        let room = |label: &'static str| div().invisible().px_2().child(tr(label));
        let actions = div()
            .relative()
            .flex()
            .flex_none()
            .gap_3()
            .child(
                div()
                    .invisible()
                    .child(Button::new("jira-copy-room").label(tr("Copy")).xsmall()),
            )
            .child(room("Show"))
            .child(room("Open"))
            .child(room("Workspace"))
            .child(room("Move"))
            .child(div().absolute().top_0().right_0().child(menu));
        div()
            .flex()
            .gap_3()
            .whitespace_nowrap()
            .text_color(cx.theme().muted_foreground)
            .children(names)
            .child(actions)
    }
}

#[cfg(test)]
mod tests {
    use super::{ListColumn, estimate, natural, shown, weight};

    #[test]
    fn the_columns_of_orca_are_shown_and_the_key_and_title_stay() {
        assert_eq!(shown(None).len(), 6);
        assert_eq!(
            shown(Some(&["sprint".to_owned()])),
            [ListColumn::Key, ListColumn::Title, ListColumn::Sprint]
        );
    }

    #[test]
    fn keys_priorities_and_estimates_are_ordered_and_written() {
        assert!(natural("AB-2", "AB-10").is_lt());
        assert!(weight("Highest") > weight("Medium") && weight("Medium") > weight(""));
        assert_eq!(estimate(Some(5400)), "1h 30m");
        assert_eq!(estimate(Some(0)), "0m");
        assert_eq!(estimate(None), "–");
    }
}
