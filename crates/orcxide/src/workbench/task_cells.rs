// The columns of the list of GitHub and what is changed from a row, and the wording, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/task-page/github/listing/Rows.tsx
//   src/renderer/src/components/task-page/github/listing/AssigneesCell.tsx
//   src/renderer/src/components/task-page/github/issue-status/StatusCell.tsx
//   src/renderer/src/components/task-page/github/pull-requests/ReviewCell.tsx
//   src/renderer/src/components/task-page/github/pull-requests/MergeCell.tsx
//   src/renderer/src/components/task-page/github/listing/Avatars.tsx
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
use super::web_picture::{avatar, github_avatar};
use crate::github::item::Target;
use crate::github::items::{About, Act, Item, Kind};
use crate::github::merge_state::{self, AutoMerge, Tone, method_label};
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

/// The pictures that a cell shows for `names`, and how many more there are: three assignees, or the first who
/// reviews; a dash for nobody.
fn pictured(page: &str, names: &[String], shown: usize, cx: &App) -> Div {
    let faces = names.iter().take(shown);
    let faces = faces.map(|name| avatar(&github_avatar(page, name), name, cx));
    let more = names.len().saturating_sub(shown);
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .children(faces)
        .children((more > 0).then(|| div().text_xs().opacity(0.6).child(format!("+{more}"))))
        .children(names.is_empty().then_some("-"))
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
        let people = self.people_cell(index, item, &target, &directory, cx);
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

    /// The pictures of who reviews a pull request or has an issue, and the menu that changes that.
    fn people_cell(
        &self,
        index: usize,
        item: &Item,
        target: &Target,
        directory: &std::path::Path,
        cx: &Context<Self>,
    ) -> AnyElement {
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
        let (workbench, of, at) = (cx.weak_entity(), target.clone(), directory.to_path_buf());
        let page = item.url.clone();
        Button::new((id, index))
            .debug_selector(move || format!("{id}-{index}"))
            .child(pictured(
                &item.url,
                given,
                if target.pull { 1 } else { 3 },
                cx,
            ))
            .tooltip(tip)
            .ghost()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                choices.iter().fold(menu, |menu, (name, on)| {
                    let (workbench, target, at) = (workbench.clone(), of.clone(), at.clone());
                    let (name, on) = (name.clone(), *on);
                    let (url, said) = (github_avatar(&page, &name), name.clone());
                    let item = PopupMenuItem::element(move |_, cx| {
                        let picture = avatar(&url, &said, cx);
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(picture)
                            .child(said.clone())
                    })
                    .checked(on);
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
            })
            .into_any_element()
    }

    /// Where a pull request stands to be merged, and the menu that merges it; nothing for what is no pull request
    /// of GitHub.
    pub(super) fn merge_cell(
        &self,
        index: usize,
        item: &Item,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if item.kind == Kind::Issue {
            let said = div().text_xs().opacity(0.6).child(tr("Issue"));
            return Some(said.into_any_element());
        }
        if item.kind != Kind::Pull || self.gitlab_item(index) {
            return None;
        }
        let (target, directory) = self.shown_target(index)?;
        let about = &item.about;
        let state = match item.done {
            "merged" => "MERGED",
            "closed" => "CLOSED",
            _ => "OPEN",
        };
        let decision = merge_state::resolve(state, about.draft, &about.standing, about.outcome);
        let colour = match decision.kind.tone() {
            Tone::Neutral => cx.theme().muted_foreground,
            Tone::Success => cx.theme().success,
            Tone::Warning => cx.theme().warning,
            Tone::Danger => cx.theme().danger,
        };
        let (workbench, url) = (cx.weak_entity(), item.url.clone());
        let chip = Button::new(("task-merge", index))
            .debug_selector(move || format!("task-merge-{index}"))
            .child(
                div()
                    .text_xs()
                    .text_color(colour)
                    .truncate()
                    .child(tr(decision.kind.label())),
            )
            .tooltip(tr(decision.tooltip()))
            .outline()
            .xsmall()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let act = |label: &'static str, how: Act, enabled: bool| {
                    let (workbench, target) = (workbench.clone(), target.clone());
                    let directory = directory.clone();
                    PopupMenuItem::new(tr(label)).disabled(!enabled).on_click(
                        move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.act_on_pull(&target, how, directory.clone(), window, cx);
                            });
                        },
                    )
                };
                let mut menu = menu;
                if let Some(auto) = decision.auto_merge {
                    let how = if auto == AutoMerge::Disable {
                        Act::DisableAutoMerge
                    } else {
                        Act::AutoMerge
                    };
                    menu = menu.item(act(auto.label(), how, true)).separator();
                }
                for method in merge_state::methods(&[], None) {
                    let how = Act::Merge(Some(method));
                    menu = menu.item(act(method_label(method), how, decision.direct_merge));
                }
                let url = url.clone();
                let open = PopupMenuItem::new(tr("Open GitHub merge box"));
                menu.item(open.on_click(move |_, _, cx| cx.open_url(&url)))
            });
        Some(chip.into_any_element())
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
