// The grouping, the order and the shown fields of the list of Linear follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/task-page/linear/issues/task-page-linear-issue-grouping.ts
//   src/renderer/src/components/task-page/linear/issues/IssueToolbar.tsx
//   src/shared/linear/issue-view-resume-state.ts
//   src/shared/linear/status-section-order.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How the issues of Linear are listed: in what sections, in what order, and with which of their fields.

use std::cmp::Ordering;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::filters::Filter;
use crate::github::trackers::Ticket;
use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::review::activity;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::workbench) enum Group {
    #[default]
    None,
    Status,
    Assignee,
    Priority,
    Team,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::workbench) enum Order {
    #[default]
    Priority,
    Updated,
    Identifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::workbench) enum Property {
    State,
    Priority,
    Assignee,
    Team,
    Labels,
    Updated,
}

const GROUPS: [Group; 5] = [
    Group::None,
    Group::Status,
    Group::Assignee,
    Group::Priority,
    Group::Team,
];
const ORDERS: [Order; 3] = [Order::Priority, Order::Updated, Order::Identifier];
const PROPERTIES: [Property; 6] = [
    Property::State,
    Property::Priority,
    Property::Assignee,
    Property::Team,
    Property::Labels,
    Property::Updated,
];

/// What was chosen. Every field is shown until it is taken away.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::workbench) struct Options {
    group: Group,
    order: Order,
    hidden: Vec<Property>,
    pub(in crate::workbench) filter: Filter,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::None => tr("No grouping"),
            Self::Status => tr("Status"),
            Self::Assignee => tr("Assignee"),
            Self::Priority => tr("Priority"),
            Self::Team => tr("Team"),
        }
    }
}

impl Order {
    fn label(self) -> &'static str {
        match self {
            Self::Priority => tr("Priority"),
            Self::Updated => tr("Updated"),
            Self::Identifier => tr("Identifier"),
        }
    }
}

impl Property {
    fn label(self) -> &'static str {
        match self {
            Self::State => tr("Status"),
            Self::Priority => tr("Priority"),
            Self::Assignee => tr("Assignee"),
            Self::Team => tr("Team"),
            Self::Labels => tr("Labels"),
            Self::Updated => tr("Updated"),
        }
    }
}

pub(super) fn priority_label(priority: u8) -> String {
    match priority {
        0 => tr("No priority").to_owned(),
        1 => tr("Urgent").to_owned(),
        2 => tr("High").to_owned(),
        3 => tr("Medium").to_owned(),
        4 => tr("Low").to_owned(),
        other => format!("P{other}"),
    }
}

/// Those without a priority come after the low ones.
const fn rank(priority: u8) -> u8 {
    if priority == 0 { 5 } else { priority }
}

/// `ENG-2` before `ENG-10`.
fn identifiers(a: &str, b: &str) -> Ordering {
    let split = |key: &str| -> (String, u64) {
        let words = key.trim_end_matches(|c: char| c.is_ascii_digit());
        let number = key[words.len()..].parse().unwrap_or_default();
        (words.to_lowercase(), number)
    };
    split(a).cmp(&split(b))
}

fn compare(order: Order, a: &Ticket, b: &Ticket) -> Ordering {
    // Linear writes every time in one way, which sorts by time.
    let newest = || b.linear.updated.cmp(&a.linear.updated);
    match order {
        Order::Updated => newest(),
        Order::Identifier => identifiers(&a.key, &b.key),
        Order::Priority => rank(a.linear.priority)
            .cmp(&rank(b.linear.priority))
            .then_with(newest),
    }
}

/// The order of the kinds of state of a workflow.
fn workflow(kind: &str) -> usize {
    const KINDS: [&str; 6] = [
        "triage",
        "backlog",
        "unstarted",
        "started",
        "completed",
        "canceled",
    ];
    KINDS
        .iter()
        .position(|one| *one == kind)
        .unwrap_or(KINDS.len())
}

/// A section of the list: what it is told apart by, its heading, and its issues.
struct Section<'a> {
    key: String,
    label: String,
    issues: Vec<(usize, &'a Ticket)>,
}

fn sections<'a>(
    mut issues: Vec<(usize, &'a Ticket)>,
    group: Group,
    order: Order,
) -> Vec<Section<'a>> {
    issues.sort_by(|(_, a), (_, b)| compare(order, a, b));
    let mut sections: Vec<Section<'a>> = Vec::new();
    for (index, ticket) in issues {
        let linear = &ticket.linear;
        let (key, label) = match group {
            Group::None => (String::new(), String::new()),
            Group::Status => (ticket.state.clone(), ticket.state.clone()),
            Group::Assignee if linear.assignee_id.is_empty() => {
                (String::new(), tr("Unassigned").to_owned())
            }
            Group::Assignee => (linear.assignee_id.clone(), linear.assignee.clone()),
            Group::Priority => (linear.priority.to_string(), priority_label(linear.priority)),
            Group::Team => (linear.team_id.clone(), linear.team.clone()),
        };
        match sections.iter_mut().find(|section| section.key == key) {
            Some(section) => section.issues.push((index, ticket)),
            None => sections.push(Section {
                key,
                label,
                issues: vec![(index, ticket)],
            }),
        }
    }
    let first = |section: &Section<'_>, of: fn(&Ticket) -> usize| {
        section.issues.iter().map(|(_, ticket)| of(ticket)).min()
    };
    match group {
        Group::Priority => sections.sort_by_key(|section| {
            first(section, |ticket| usize::from(rank(ticket.linear.priority)))
        }),
        // Teams share names of states, so a section goes where the earliest of its kinds does.
        Group::Status => sections
            .sort_by_key(|section| first(section, |ticket| workflow(&ticket.linear.state_kind))),
        Group::None | Group::Assignee | Group::Team => {}
    }
    sections
}

impl Workbench {
    /// The fields of a row of Linear, after its key and title.
    pub(in crate::workbench) fn linear_cells(&self, ticket: &Ticket) -> Vec<Div> {
        let hidden = &self.kept.view.linear_list.hidden;
        let linear = &ticket.linear;
        PROPERTIES
            .into_iter()
            .filter(|property| !hidden.contains(property))
            .map(|property| match property {
                Property::State => ticket.state.clone(),
                Property::Priority => priority_label(linear.priority),
                Property::Assignee if linear.assignee.is_empty() => tr("Unassigned").to_owned(),
                Property::Assignee => linear.assignee.clone(),
                Property::Team => linear.team.clone(),
                Property::Labels => linear.labels.join(", "),
                Property::Updated => activity::since(&linear.updated),
            })
            .filter(|said| !said.is_empty())
            .map(|said| div().flex_none().max_w(px(160.)).truncate().child(said))
            .collect()
    }

    /// The rows of a page of issues of Linear, sorted, under the headings of the grouping.
    pub(in crate::workbench) fn linear_grouped<'a>(
        &self,
        issues: Vec<(usize, &'a Ticket)>,
        row: impl Fn(usize, &'a Ticket) -> Div,
        cx: &Context<Self>,
    ) -> Vec<Div> {
        let options = &self.kept.view.linear_list;
        let grouped = options.group != Group::None;
        let mut rows = Vec::new();
        for (n, section) in sections(issues, options.group, options.order)
            .into_iter()
            .enumerate()
        {
            let folded = grouped && self.review.linear.folded.contains(&section.key);
            if grouped {
                let key = section.key.clone();
                let arrow = if folded { "▸" } else { "▾" };
                rows.push(
                    div().child(
                        div()
                            .id(("linear-section", n))
                            .debug_selector(move || format!("linear-section-{n}"))
                            .flex()
                            .gap_2()
                            .cursor_pointer()
                            .child(arrow)
                            .child(section.label.clone())
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(section.issues.len().to_string()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let folded = &mut this.review.linear.folded;
                                if !folded.remove(&key) {
                                    folded.insert(key.clone());
                                }
                                cx.notify();
                            })),
                    ),
                );
            }
            if !folded {
                rows.extend(
                    section
                        .issues
                        .into_iter()
                        .map(|(index, ticket)| row(index, ticket)),
                );
            }
        }
        rows
    }

    /// The button "View", with the grouping, the ordering and the fields.
    pub(in crate::workbench) fn linear_view_menu(&self, cx: &Context<Self>) -> Div {
        let options = self.kept.view.linear_list.clone();
        let workbench = cx.weak_entity();
        let menu = Button::new("linear-view-options")
            .debug_selector(|| "linear-view-options".to_owned())
            .label(tr("View"))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let item = |menu: PopupMenu,
                            label: &'static str,
                            checked: bool,
                            edit: fn(&mut Options, usize),
                            n: usize| {
                    let workbench = workbench.clone();
                    menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                        move |_, _, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.arrange_window(|view| edit(&mut view.linear_list, n), cx);
                                cx.notify();
                            });
                        },
                    ))
                };
                let mut menu = menu.label(tr("Grouping"));
                for (n, group) in GROUPS.into_iter().enumerate() {
                    menu = item(
                        menu,
                        group.label(),
                        options.group == group,
                        |options, n| options.group = GROUPS[n],
                        n,
                    );
                }
                menu = menu.separator().label(tr("Ordering"));
                for (n, order) in ORDERS.into_iter().enumerate() {
                    menu = item(
                        menu,
                        order.label(),
                        options.order == order,
                        |options, n| options.order = ORDERS[n],
                        n,
                    );
                }
                menu = menu.separator().label(tr("Display properties"));
                for (n, property) in PROPERTIES.into_iter().enumerate() {
                    menu = item(
                        menu,
                        property.label(),
                        !options.hidden.contains(&property),
                        |options, n| {
                            let property = PROPERTIES[n];
                            if options.hidden.contains(&property) {
                                options.hidden.retain(|one| *one != property);
                            } else {
                                options.hidden.push(property);
                            }
                        },
                        n,
                    );
                }
                menu
            });
        div().child(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, Order, sections};
    use crate::github::trackers::{LinearFields, Ticket, Tracker};

    fn ticket(key: &str, state: &str, kind: &str, priority: u8) -> Ticket {
        Ticket {
            tracker: Tracker::Linear,
            key: key.to_owned(),
            title: String::new(),
            url: String::new(),
            state: state.to_owned(),
            category: String::new(),
            status: String::new(),
            cells: crate::github::trackers::Cells::default(),
            linear: LinearFields {
                state_kind: kind.to_owned(),
                priority,
                ..LinearFields::default()
            },
        }
    }

    #[test]
    fn sections_follow_the_workflow_and_the_priority_with_none_last() {
        let tickets = [
            ticket("A-10", "Done", "completed", 0),
            ticket("A-2", "Todo", "unstarted", 3),
            ticket("A-3", "Done", "completed", 1),
        ];
        let listed = |group, order| {
            sections(tickets.iter().enumerate().collect(), group, order)
                .into_iter()
                .map(|section| {
                    let keys: Vec<_> = section.issues.iter().map(|(_, t)| t.key.clone()).collect();
                    keys.join(" ")
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(Group::None, Order::Priority), ["A-3 A-2 A-10"]);
        assert_eq!(listed(Group::None, Order::Identifier), ["A-2 A-3 A-10"]);
        assert_eq!(listed(Group::Status, Order::Priority), ["A-2", "A-3 A-10"]);
        assert_eq!(
            listed(Group::Priority, Order::Identifier),
            ["A-3", "A-2", "A-10"]
        );
    }
}
