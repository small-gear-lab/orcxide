// The filters of the tasks and what they keep follow Orca (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/renderer/src/components/github/PRFilterDropdowns.tsx
//   src/renderer/src/components/task-page/RepositoryScope.tsx
//   src/renderer/src/components/task-page/PaginationBar.tsx
//   src/renderer/src/components/task-page/task-page-localized-options.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the list of the tasks can be narrowed by beyond its states: authors, labels, repositories, the presets of the
//! trackers, and the view it starts with.

use std::fs;
use std::path::PathBuf;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::folder_name;
use crate::github::query::{Filter, Kinds, Reviewer, State, Whose};
use crate::github::trackers::Preset;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// Which of the two a login is as a reviewer.
type Kind = fn(String) -> Reviewer;

/// What the file of the view holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    repositories: Vec<PathBuf>,
    /// The filter that the list starts with.
    kinds: Kinds,
    state: State,
    whose: Whose,
    author: Option<String>,
    labels: Vec<String>,
    reviewer: Option<Reviewer>,
    draft: bool,
    jira: super::jira::Kept,
    linear: super::linear::Mode,
    /// The template of one's own for a prompt of Jira.
    jira_template: Option<String>,
}

impl Workbench {
    /// Start with the repositories and the view that `file` keeps.
    pub fn set_task_view_file(&mut self, file: PathBuf) {
        let kept = read(&file);
        self.review.repositories = kept.repositories;
        let filter = &mut self.review.filter;
        (filter.kinds, filter.state, filter.whose) = (kept.kinds, kept.state, kept.whose);
        (filter.author, filter.labels) = (kept.author, kept.labels);
        (filter.reviewer, filter.draft) = (kept.reviewer, kept.draft);
        self.review.jira.kept = kept.jira;
        self.review.linear.mode = kept.linear;
        self.review.jira_template = kept.jira_template;
        self.review.view_file = Some(file);
    }

    /// Change what the file keeps, and say when it cannot be written.
    /// Keep how the list of Jira is narrowed.
    pub(super) fn keep_jira(&mut self, cx: &mut Context<Self>) {
        let jira = self.review.jira.kept.clone();
        self.keep_view(|kept| kept.jira = jira, cx);
    }

    /// Keep what the list of Linear is of.
    pub(in crate::workbench) fn keep_linear(&mut self, cx: &mut Context<Self>) {
        let mode = self.review.linear.mode;
        self.keep_view(|kept| kept.linear = mode, cx);
    }

    /// Keep the template of one's own for a prompt of Jira.
    pub(in crate::workbench) fn keep_jira_template(
        &mut self,
        template: String,
        cx: &mut Context<Self>,
    ) {
        self.review.jira_template = Some(template.clone());
        self.keep_view(|kept| kept.jira_template = Some(template), cx);
    }

    fn keep_view(&mut self, change: impl FnOnce(&mut Kept), cx: &mut Context<Self>) -> bool {
        let Some(file) = &self.review.view_file else {
            return false;
        };
        let mut kept = read(file);
        change(&mut kept);
        let written = serde_json::to_string(&kept)
            .map_err(std::io::Error::other)
            .and_then(|text| fs::write(file, text));
        if let Err(error) = written {
            self.tell(error.to_string(), cx);
            return false;
        }
        true
    }

    fn keep_default_view(&mut self, cx: &mut Context<Self>) {
        let filter = self.review.filter.clone();
        let kept = self.keep_view(
            |kept| {
                (kept.kinds, kept.state, kept.whose) = (filter.kinds, filter.state, filter.whose);
                (kept.author, kept.labels) = (filter.author, filter.labels);
                (kept.reviewer, kept.draft) = (filter.reviewer, filter.draft);
            },
            cx,
        );
        if kept {
            self.tell(tr("Default view saved"), cx);
        }
    }

    /// List these repositories; none lists all of them.
    pub(in crate::workbench) fn choose_repositories(
        &mut self,
        repositories: Vec<PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.review.repositories.clone_from(&repositories);
        self.keep_view(|kept| kept.repositories = repositories, cx);
        self.filter_tasks(|_| {}, window, cx);
    }

    fn choose_tracker_preset(
        &mut self,
        preset: Preset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.review.preset = preset;
        self.review.linear.page = 0;
        // A view takes the place of what was searched for.
        self.leave_jira_search(window, cx);
        self.tasks.tickets.clear();
        self.ask_trackers(window, cx);
        cx.notify();
    }

    /// The menus of the filter beside its states, and the button that keeps it.
    pub(super) fn narrowing(&self, cx: &Context<Self>) -> Div {
        let filter = &self.review.filter;
        let workbench = cx.weak_entity();

        let mut authors = vec!["@me".to_owned()];
        authors.extend(self.tasks.authors.iter().cloned());
        if let Some(author) = filter.author.clone().filter(|a| !authors.contains(a)) {
            authors.push(author);
        }
        let chosen = filter.author.clone();
        let of = workbench.clone();
        let label = chosen.as_ref().map_or_else(
            || tr("Author").to_owned(),
            |author| trf("Author: {}", &[author]),
        );
        let author = Button::new("filter-author")
            .debug_selector(|| "filter-author".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                authors.iter().fold(menu, |menu, author| {
                    let (of, author) = (of.clone(), author.clone());
                    let on = chosen.as_ref() == Some(&author);
                    let item = PopupMenuItem::new(author.clone()).checked(on);
                    menu.item(item.on_click(move |_, window, cx| {
                        let author = (!on).then(|| author.clone());
                        let _ = of.update(cx, |this, cx| {
                            this.filter_tasks(|filter| set_author(filter, author), window, cx);
                        });
                    }))
                })
            });

        let mut labels = self.tasks.labels.clone();
        let missing: Vec<String> = filter
            .labels
            .iter()
            .filter(|label| !labels.contains(label))
            .cloned()
            .collect();
        labels.extend(missing);
        let chosen = filter.labels.clone();
        let of = workbench.clone();
        let label = if chosen.is_empty() {
            tr("Label").to_owned()
        } else {
            trf("Label: {}", &[&chosen.join(", ")])
        };
        let label = Button::new("filter-label")
            .debug_selector(|| "filter-label".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                labels.iter().fold(menu, |menu, label| {
                    let (of, label) = (of.clone(), label.clone());
                    let on = chosen.contains(&label);
                    let item = PopupMenuItem::new(label.clone()).checked(on);
                    menu.item(item.on_click(move |_, window, cx| {
                        let label = label.clone();
                        let _ = of.update(cx, |this, cx| {
                            this.filter_tasks(
                                |filter| toggle(&mut filter.labels, label),
                                window,
                                cx,
                            );
                        });
                    }))
                })
            });

        // Orca asks only GitHub for these, and only of pull requests.
        let of_pulls = filter.pulls() && !self.tasks.gitlab;
        let reviewer = of_pulls.then(|| self.reviewer_menu(workbench, cx));
        let draft = of_pulls.then(|| {
            button("filter-draft", tr("Draft only"), filter.draft, cx)
                .debug_selector(|| "filter-draft".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.filter_tasks(|filter| filter.draft = !filter.draft, window, cx);
                }))
        });

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().child(author))
            .child(div().child(label))
            .children(reviewer)
            .children(draft)
            .children(self.repository_menu(cx))
            .when(self.review.view_file.is_some(), |row| {
                row.child(
                    button("filter-default", tr("Set as default view"), false, cx)
                        .debug_selector(|| "filter-default".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.keep_default_view(cx))),
                )
            })
    }

    /// The reviewer: one who is asked for a review, or one who gave it.
    fn reviewer_menu(&self, of: WeakEntity<Self>, _: &Context<Self>) -> Div {
        let chosen = self.review.filter.reviewer.clone();
        let mut logins = vec!["@me".to_owned()];
        logins.extend(self.tasks.authors.iter().cloned());
        if let Some(Reviewer::From(login) | Reviewer::By(login)) = &chosen
            && !logins.contains(login)
        {
            logins.push(login.clone());
        }
        let label = match &chosen {
            None => tr("Review from").to_owned(),
            Some(Reviewer::From(login)) => trf("Review from: {}", &[login]),
            Some(Reviewer::By(login)) => trf("Reviewed by: {}", &[login]),
        };
        let menu = Button::new("filter-reviewer")
            .debug_selector(|| "filter-reviewer".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                let kinds: [(&str, Kind); 2] = [
                    (tr("Review requested"), Reviewer::From),
                    (tr("Reviewed by"), Reviewer::By),
                ];
                kinds.into_iter().fold(menu, |menu, (title, kind)| {
                    logins.iter().fold(menu.label(title), |menu, login| {
                        let (of, reviewer) = (of.clone(), kind(login.clone()));
                        let on = chosen.as_ref() == Some(&reviewer);
                        let item = PopupMenuItem::new(login.clone()).checked(on);
                        menu.item(item.on_click(move |_, window, cx| {
                            let reviewer = (!on).then(|| reviewer.clone());
                            let _ = of.update(cx, |this, cx| {
                                this.filter_tasks(
                                    |filter| set_reviewer(filter, reviewer),
                                    window,
                                    cx,
                                );
                            });
                        }))
                    })
                })
            });
        div().child(menu)
    }

    /// The menu of the repositories that are listed, when there is more than one to choose.
    fn repository_menu(&self, cx: &Context<Self>) -> Option<Div> {
        let all = self.all_repositories();
        let chosen = self.review.repositories.clone();
        if all.len() < 2 && chosen.is_empty() {
            return None;
        }
        let label = match chosen.as_slice() {
            [] => tr("All repositories").to_owned(),
            [one] => folder_name(one),
            several => trf("{} repositories", &[&several.len().to_string()]),
        };
        let workbench = cx.weak_entity();
        let menu = Button::new("filter-repositories")
            .debug_selector(|| "filter-repositories".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let choice = |name: String, on: bool, to: Vec<PathBuf>| {
                    let workbench = workbench.clone();
                    PopupMenuItem::new(name)
                        .checked(on)
                        .on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.choose_repositories(to.clone(), window, cx);
                            });
                        })
                };
                // Nothing chosen is all of them.
                let menu = menu.scrollable(true).max_h(px(320.)).item(choice(
                    tr("All repositories").to_owned(),
                    chosen.is_empty(),
                    Vec::new(),
                ));
                all.iter().fold(menu, |menu, repository| {
                    let mut to = if chosen.is_empty() {
                        all.clone()
                    } else {
                        chosen.clone()
                    };
                    let on = to.contains(repository);
                    toggle(&mut to, repository.clone());
                    if to.len() == all.len() {
                        to.clear();
                    }
                    menu.item(choice(folder_name(repository), on, to))
                })
            });
        Some(div().child(menu))
    }

    /// The presets of the trackers, when one of them is set up.
    pub(super) fn tracker_presets(&self, cx: &Context<Self>) -> Option<Div> {
        let jira = self.jira_listed();
        let offered = jira
            || !self.tasks.tickets.is_empty()
            || self.tasks.tickets_said.is_some()
            || self.review.preset != Preset::default();
        let presets = [
            ("preset-assigned", tr("Assigned"), Preset::Assigned),
            ("preset-reported", tr("Reported"), Preset::Reported),
            ("preset-all", tr("All Open"), Preset::All),
            ("preset-done", tr("Done"), Preset::Done),
        ];
        let chosen = self.review.preset;
        // While Jira is searched, or shows what has a workspace, no view is chosen.
        let elsewhere = self.jira_narrowed();
        offered.then(|| {
            div()
                .flex()
                .flex_wrap()
                .flex_none()
                .gap_1()
                .child("Linear / Jira")
                .children(presets.map(|(id, label, preset)| {
                    button(id, label, preset == chosen && !elsewhere, cx)
                        .debug_selector(move || id.to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_tracker_preset(preset, window, cx);
                        }))
                }))
        })
    }

    /// A button for each page that is near, the first and the last.
    pub(super) fn numbered_pages(&self, pages: usize, cx: &Context<Self>) -> Div {
        let page = self.review.filter.page;
        let go = |id: SharedString, label: String, to: usize, chosen: bool| {
            let selector = id.clone();
            button(id, label, chosen, cx)
                .debug_selector(move || selector.to_string())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.review.filter.page = to;
                    this.ask_page(window, cx);
                }))
        };
        let mut row = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap_1();
        let last = pages.saturating_sub(1);
        if page > 0 {
            row = row.child(go(
                "page-before".into(),
                tr("Previous").to_owned(),
                page - 1,
                false,
            ));
        }
        for (at, number) in shown_pages(page, pages).into_iter().enumerate() {
            row = match number {
                Some(number) => row.child(go(
                    format!("page-{}", number + 1).into(),
                    (number + 1).to_string(),
                    number,
                    number == page,
                )),
                None => row.child(div().id(("page-gap", at)).child("…")),
            };
        }
        if page < last {
            row = row.child(go(
                "page-after".into(),
                tr("Next").to_owned(),
                page + 1,
                false,
            ));
        }
        row
    }
}

fn read(file: &std::path::Path) -> Kept {
    let text = fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Choose whose are listed by name, in place of the choice of the user's own.
fn set_author(filter: &mut Filter, author: Option<String>) {
    if author.is_some() && filter.whose == Whose::Mine {
        filter.whose = Whose::Anyone;
    }
    filter.author = author;
}

fn set_reviewer(filter: &mut Filter, reviewer: Option<Reviewer>) {
    if reviewer.is_some() && filter.whose == Whose::ReviewRequested {
        filter.whose = Whose::Anyone;
    }
    filter.reviewer = reviewer;
}

fn toggle<T: PartialEq>(list: &mut Vec<T>, one: T) {
    if let Some(at) = list.iter().position(|held| *held == one) {
        list.remove(at);
    } else {
        list.push(one);
    }
}

/// The pages that have a button: the first, the last and two on each side of the one that is shown. None stands for
/// those that are left out.
fn shown_pages(page: usize, pages: usize) -> Vec<Option<usize>> {
    let mut shown = Vec::new();
    for number in 0..pages {
        if number == 0 || number + 1 == pages || number.abs_diff(page) <= 2 {
            shown.push(Some(number));
        } else if shown.last() != Some(&None) {
            shown.push(None);
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::shown_pages;

    #[::core::prelude::v1::test]
    fn the_pages_near_the_shown_one_and_both_ends_have_buttons() {
        assert_eq!(shown_pages(0, 2), [Some(0), Some(1)]);
        assert_eq!(
            shown_pages(5, 10),
            [
                Some(0),
                None,
                Some(3),
                Some(4),
                Some(5),
                Some(6),
                Some(7),
                None,
                Some(9)
            ]
        );
    }
}
