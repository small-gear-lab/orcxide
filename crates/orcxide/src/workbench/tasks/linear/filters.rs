// The filters of the issues of Linear by their attributes, and their words, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/task-page/linear/filters/linear-issue-attribute-filter-dropdowns.tsx
//   src/renderer/src/components/task-page/linear/filters/linear-issue-view-storage.ts
//   src/main/linear/issues/issue-list-filter.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which issues of Linear are listed: by team, status, priority, assignee and labels.

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::list::priority_label;
use crate::github::linear_browse::Ask;
use crate::github::trackers::Ticket;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attribute {
    Team,
    Status,
    Priority,
    Assignee,
    Labels,
}

const ATTRIBUTES: [Attribute; 5] = [
    Attribute::Team,
    Attribute::Status,
    Attribute::Priority,
    Attribute::Assignee,
    Attribute::Labels,
];

impl Attribute {
    fn label(self) -> &'static str {
        match self {
            Self::Team => tr("Team"),
            Self::Status => tr("Status"),
            Self::Priority => tr("Priority"),
            Self::Assignee => tr("Assignee"),
            Self::Labels => tr("Labels"),
        }
    }

    /// What an issue has of it, as what is kept and what is shown.
    fn of(self, ticket: &Ticket) -> Vec<(String, String)> {
        let linear = &ticket.linear;
        let one = |key: &str, said: &str| vec![(key.to_owned(), said.to_owned())];
        match self {
            Self::Team => one(&linear.team_id, &linear.team),
            Self::Status => one(&ticket.state, &ticket.state),
            Self::Priority => one(
                &linear.priority.to_string(),
                &priority_label(linear.priority),
            ),
            Self::Assignee if linear.assignee_id.is_empty() => one("", tr("Unassigned")),
            Self::Assignee => one(&linear.assignee_id, &linear.assignee),
            Self::Labels => (linear.labels.iter())
                .map(|label| (label.clone(), label.clone()))
                .collect(),
        }
    }
}

/// What was chosen of each attribute; nothing chosen of one keeps every issue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::workbench) struct Filter {
    teams: BTreeSet<String>,
    statuses: BTreeSet<String>,
    priorities: BTreeSet<String>,
    assignees: BTreeSet<String>,
    labels: BTreeSet<String>,
}

impl Filter {
    const fn chosen(&self, attribute: Attribute) -> &BTreeSet<String> {
        match attribute {
            Attribute::Team => &self.teams,
            Attribute::Status => &self.statuses,
            Attribute::Priority => &self.priorities,
            Attribute::Assignee => &self.assignees,
            Attribute::Labels => &self.labels,
        }
    }

    fn toggle(&mut self, attribute: Attribute, key: &str) {
        let chosen = match attribute {
            Attribute::Team => &mut self.teams,
            Attribute::Status => &mut self.statuses,
            Attribute::Priority => &mut self.priorities,
            Attribute::Assignee => &mut self.assignees,
            Attribute::Labels => &mut self.labels,
        };
        if !chosen.remove(key) {
            chosen.insert(key.to_owned());
        }
    }

    /// An issue is kept when it has one of what was chosen of every attribute.
    pub(in crate::workbench) fn keeps(&self, ticket: &Ticket) -> bool {
        ATTRIBUTES.into_iter().all(|attribute| {
            let chosen = self.chosen(attribute);
            chosen.is_empty()
                || attribute
                    .of(ticket)
                    .iter()
                    .any(|(key, _)| chosen.contains(key))
        })
    }

    /// The same as Linear is asked it, so that issues beyond the ones that were read are found too; `null` where
    /// nothing is chosen. States and labels are asked for by their names, as they are kept.
    pub(in crate::workbench) fn asked(&self) -> Value {
        let mut asked = serde_json::Map::new();
        let mut say = |key: &str, value: Value| {
            asked.insert(key.to_owned(), value);
        };
        if !self.teams.is_empty() {
            say("team", json!({ "id": { "in": self.teams } }));
        }
        if !self.statuses.is_empty() {
            say("state", json!({ "name": { "in": self.statuses } }));
        }
        if !self.priorities.is_empty() {
            let numbers = self.priorities.iter().filter_map(|p| p.parse::<i64>().ok());
            say("priority", json!({ "in": numbers.collect::<Vec<_>>() }));
        }
        // An empty key stands for the issues without an assignee.
        let people: Vec<&String> = self.assignees.iter().filter(|a| !a.is_empty()).collect();
        let nobody = self.assignees.contains("");
        let nobody_too = json!({ "assignee": { "null": true } });
        match (people.is_empty(), nobody) {
            (true, false) => {}
            (true, true) => say("assignee", json!({ "null": true })),
            (false, false) => say("assignee", json!({ "id": { "in": people } })),
            (false, true) => say(
                "or",
                json!([{ "assignee": { "id": { "in": people } } }, nobody_too]),
            ),
        }
        if !self.labels.is_empty() {
            say(
                "labels",
                json!({ "some": { "name": { "in": self.labels } } }),
            );
        }
        if asked.is_empty() {
            Value::Null
        } else {
            Value::Object(asked)
        }
    }

    fn count(&self) -> usize {
        ATTRIBUTES
            .into_iter()
            .filter(|attribute| !self.chosen(*attribute).is_empty())
            .count()
    }
}

/// The values of an attribute that the issues have, and those that are chosen although no issue has them now.
fn values<'a>(
    attribute: Attribute,
    filter: &Filter,
    tickets: impl IntoIterator<Item = &'a Ticket>,
) -> Vec<(String, String)> {
    let mut found: BTreeMap<String, String> = tickets
        .into_iter()
        .filter(|ticket| !ticket.linear.team_id.is_empty())
        .flat_map(|ticket| attribute.of(ticket))
        .collect();
    for key in filter.chosen(attribute) {
        found.entry(key.clone()).or_insert_with(|| key.clone());
    }
    let mut found: Vec<(String, String)> = found.into_iter().collect();
    if attribute != Attribute::Priority {
        found.sort_by_key(|(_, said)| said.to_lowercase());
    }
    found
}

impl Workbench {
    /// The button "Filters", with a submenu for each attribute.
    pub(in crate::workbench) fn linear_filter_menu(&self, cx: &Context<Self>) -> Div {
        let filter = self.kept.view.linear_list.filter.clone();
        let offered: Vec<(Attribute, Vec<(String, String)>)> = ATTRIBUTES
            .into_iter()
            .map(|attribute| {
                (attribute, {
                    let read = self.tasks.tickets.iter();
                    values(attribute, &filter, read.chain(&self.review.linear.offered))
                })
            })
            .collect();
        let label = match filter.count() {
            0 => tr("Filters").to_owned(),
            count => trf("Filters ({})", &[&count.to_string()]),
        };
        let workbench = cx.weak_entity();
        let menu = Button::new("linear-filters")
            .debug_selector(|| "linear-filters".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |mut menu: PopupMenu, window, cx| {
                for (attribute, values) in &offered {
                    let (attribute, values) = (*attribute, values.clone());
                    let (filter, workbench) = (filter.clone(), workbench.clone());
                    menu = menu.submenu(attribute.label(), window, cx, move |menu, _, _| {
                        values.iter().fold(
                            menu.scrollable(true).max_h(px(320.)),
                            |menu, (key, said)| {
                                let (of, key) = (workbench.clone(), key.clone());
                                let item = PopupMenuItem::new(said.clone())
                                    .checked(filter.chosen(attribute).contains(&key));
                                menu.item(item.on_click(move |_, window, cx| {
                                    let _ = of.update(cx, |this, cx| {
                                        this.change_linear_filter(
                                            |filter| filter.toggle(attribute, &key),
                                            window,
                                            cx,
                                        );
                                    });
                                }))
                            },
                        )
                    });
                }
                let of = workbench.clone();
                let clear =
                    PopupMenuItem::new(tr("Clear all filters")).on_click(move |_, window, cx| {
                        let _ = of.update(cx, |this, cx| {
                            this.change_linear_filter(
                                |filter| *filter = Filter::default(),
                                window,
                                cx,
                            );
                        });
                    });
                menu.separator().item(clear)
            });
        div().child(menu)
    }

    fn change_linear_filter(
        &mut self,
        change: impl FnOnce(&mut Filter),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.arrange_window(|view| change(&mut view.linear_list.filter), cx);
        self.review.linear.page = 0;
        // Linear filters the issues of a preset itself; the others are filtered here, among what was read.
        if matches!(self.linear_ask(), Ask::Preset(..)) {
            self.linear_changed(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Attribute, Filter};
    use crate::github::trackers::{Cells, LinearFields, Ticket, Tracker};

    #[test]
    fn an_issue_is_kept_when_it_has_one_of_each_chosen_attribute() {
        let ticket = Ticket {
            tracker: Tracker::Linear,
            key: "A-1".to_owned(),
            title: String::new(),
            url: String::new(),
            state: "Todo".to_owned(),
            category: String::new(),
            status: String::new(),
            cells: Cells::default(),
            linear: LinearFields {
                team_id: "t1".to_owned(),
                labels: vec!["bug".to_owned()],
                ..LinearFields::default()
            },
        };
        let mut filter = Filter::default();
        assert!(filter.keeps(&ticket));
        filter.toggle(Attribute::Team, "t1");
        filter.toggle(Attribute::Labels, "bug");
        filter.toggle(Attribute::Labels, "ui");
        filter.toggle(Attribute::Assignee, "");
        assert!(filter.keeps(&ticket));
        assert_eq!(filter.count(), 3);
        filter.toggle(Attribute::Status, "Done");
        assert!(!filter.keeps(&ticket));
        filter.toggle(Attribute::Status, "Done");
        assert!(filter.keeps(&ticket));
    }
}
