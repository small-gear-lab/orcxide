// The columns of the list of GitHub and what is changed from a row, and the wording, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/task-page/github/listing/Rows.tsx
//   src/renderer/src/components/task-page/github/listing/AssigneesCell.tsx
//   src/renderer/src/components/task-page/github/issue-status/StatusCell.tsx
//   src/renderer/src/components/task-page/github/pull-requests/ReviewCell.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Who wrote an item and when it changed, its labels, and who it is given to and how it stands, which are
//! changed from the row.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use jiff::Timestamp;

use super::Workbench;
use super::automations::words;
use crate::github::item::Target;
use crate::github::items::{About, Item, Kind};
use crate::github::write::{Given, Reason, Write};
use crate::i18n::{tr, trf};

/// The labels that a row shows.
const LABELS: usize = 3;

/// The words under the title of a row: who opened it, that it is a draft, and its labels.
pub(super) fn context(item: &Item, cx: &App) -> Option<Div> {
    let about = &item.about;
    if !matches!(item.kind, Kind::Pull | Kind::Issue) || *about == About::default() {
        return None;
    }
    let theme = cx.theme();
    let author = if about.author.is_empty() {
        tr("unknown author").to_owned()
    } else {
        about.author.clone()
    };
    let labels = about.labels.iter().take(LABELS).map(|(name, color)| {
        let color = u32::from_str_radix(color, 16).ok();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .children(color.map(|color| div().size(px(6.)).rounded_full().bg(rgb(color))))
            .child(name.clone())
    });
    Some(
        div()
            .flex()
            .items_center()
            .gap_2()
            .overflow_hidden()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(author)
            .children(about.draft.then(|| tr("Draft")))
            .children(labels),
    )
}

/// The names that a cell says, three of them at most.
fn named(names: &[String]) -> String {
    let shown = names.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    match names.len().checked_sub(3) {
        Some(more) if more > 0 => format!("{shown} +{more}"),
        _ if names.is_empty() => "-".to_owned(),
        _ => shown,
    }
}

impl Workbench {
    /// Who the item is given to, or who reviews it; its state where that is changed from here; and when it last
    /// changed.
    pub(super) fn task_cells(
        &self,
        index: usize,
        item: &Item,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let Some((target, directory)) = self.shown_target(index) else {
            return Vec::new();
        };
        if !matches!(item.kind, Kind::Pull | Kind::Issue) || self.gitlab_item(index) {
            return Vec::new();
        }
        let about = &item.about;
        let people = &self.tasks.authors;
        let (what, given): (Given, &[String]) = if target.pull {
            (Given::Reviewers, &about.reviewers)
        } else {
            (Given::Assignees, &about.assignees)
        };
        // Nobody reviews their own.
        let offered = people
            .iter()
            .filter(|person| !target.pull || **person != about.author);
        let mut all: Vec<String> = offered.cloned().collect();
        let others: Vec<String> = given.iter().filter(|n| !all.contains(n)).cloned().collect();
        all.extend(others);
        let choices: Vec<(String, bool)> = all
            .into_iter()
            .map(|name| {
                let on = given.contains(&name);
                (name, on)
            })
            .collect();
        let id = if target.pull {
            "task-reviewers"
        } else {
            "task-assignees"
        };
        let tip = if !given.is_empty() {
            let names = given.join(", ");
            if target.pull {
                trf("Edit reviewers: {}", &[&names])
            } else {
                trf("Assigned to {}", &[&names])
            }
        } else if target.pull {
            tr("Reviewers").to_owned()
        } else {
            tr("Assign issue").to_owned()
        };
        let (workbench, of, at) = (cx.weak_entity(), target.clone(), directory.clone());
        let people = Button::new((id, index))
            .debug_selector(move || format!("{id}-{index}"))
            .label(named(given))
            .tooltip(tip)
            .ghost()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                choices.iter().fold(menu, |menu, (name, on)| {
                    let (workbench, target, at) = (workbench.clone(), of.clone(), at.clone());
                    let (name, on) = (name.clone(), *on);
                    let item = PopupMenuItem::new(name.clone()).checked(on);
                    menu.item(item.on_click(move |_, window, cx| {
                        let one = vec![name.clone()];
                        let (add, remove) = if on {
                            (Vec::new(), one)
                        } else {
                            (one, Vec::new())
                        };
                        let write = Write::Assign {
                            target: target.clone(),
                            what,
                            add,
                            remove,
                        };
                        let _ = workbench.update(cx, |this, cx| {
                            this.ask_write(write, at.clone(), window, cx);
                        });
                    }))
                })
            });
        let state = (!target.pull).then(|| Self::state_cell(index, item, &target, directory, cx));
        let updated = about.updated.map(|at| {
            let said = words::relative(at, Timestamp::now().as_second());
            let full = words::date_time(at);
            div()
                .id(("task-updated", index))
                .text_xs()
                .opacity(0.6)
                .child(said)
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                })
                .into_any_element()
        });
        [
            Some(div().max_w_48().truncate().child(people).into_any_element()),
            state,
            updated,
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Whether an issue is open, and the menu that closes it or opens it again.
    fn state_cell(
        index: usize,
        item: &Item,
        target: &Target,
        directory: std::path::PathBuf,
        cx: &Context<Self>,
    ) -> AnyElement {
        let closed = !item.done.is_empty();
        let (workbench, target) = (cx.weak_entity(), target.clone());
        Button::new(("task-state", index))
            .debug_selector(move || format!("task-state-{index}"))
            .label(tr(if closed { "Closed" } else { "Open" }))
            .outline()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let choices = [
                    ("Open", !closed, None),
                    ("Close as completed", false, Some(Reason::Completed)),
                    ("Close as not planned", false, Some(Reason::NotPlanned)),
                ];
                let menu = choices.into_iter().fold(menu, |menu, (label, on, reason)| {
                    let (workbench, target) = (workbench.clone(), target.clone());
                    let directory = directory.clone();
                    let item = PopupMenuItem::new(tr(label))
                        .checked(on)
                        // What is so already is not asked for again.
                        .disabled(closed == reason.is_some());
                    menu.item(item.on_click(move |_, window, cx| {
                        let target = target.clone();
                        let write = match reason {
                            None => Write::Reopen { target },
                            Some(_) => Write::Close { target, reason },
                        };
                        let _ = workbench.update(cx, |this, cx| {
                            this.ask_write(write, directory.clone(), window, cx);
                        });
                    }))
                });
                // Which issue it repeats is chosen in the page of the issue, which is opened for it.
                let (workbench, target) = (workbench.clone(), target.clone());
                let directory = directory.clone();
                let duplicate = PopupMenuItem::new(tr("Close as duplicate")).disabled(closed);
                menu.item(duplicate.on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.open_item(target.clone(), directory.clone(), window, cx);
                        this.pick_duplicate(window, cx);
                    });
                }))
            })
            .into_any_element()
    }
}
