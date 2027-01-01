//! The open pull requests and issues of the repository that is shown.

use super::bot_send::Task;
use super::dialog::button;
use super::page::nothing;
use super::ssh_hosts::items::ForHost;
use super::tours::TourTarget;
use crate::github::query::{Filter, Kinds, State, Whose};
use crate::i18n::{tr, trf};
use crate::remotes::Remote;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Details, Link, LinkSource, NewWorktree};

use super::{Overlay, Workbench};
use crate::backend::Change;
use crate::github::Gh;
use crate::github::hosted::item::{self, Reference, Todo};
use crate::github::hosted::{self, Provider};
use crate::github::issue_source::{IssueSource, Sources};
use crate::github::item::clean;
use crate::github::items::{Act, Item, Kind, Listing, feedback, fetch_pull, list};
use crate::github::linear_browse::PAGE;
use crate::github::trackers::{self, Ticket, Tracker};

mod issue_source;
pub(super) mod jira;
pub(super) mod linear;
mod view;

/// The list that is shown.
#[derive(Default)]
pub(super) struct Tasks {
    pub(super) repository: Option<PathBuf>,
    pub(super) items: Vec<Item>,
    /// Whether another page follows, and whether the list is one that is filtered.
    pub(super) more: bool,
    pub(super) filtered: bool,
    /// Whether the list is of GitLab.
    pub(super) gitlab: bool,
    /// The two repositories of the fork that is listed.
    sources: Option<Sources>,
    /// What was chosen for each fork, as the settings say.
    issue_sources: BTreeMap<PathBuf, IssueSource>,
    /// The repository of each item and whether it is of GitLab, in the order of the items.
    homes: Vec<(PathBuf, bool)>,
    /// How many pages there are, when that was counted.
    pages: Option<usize>,
    /// Who and which labels the filter can be given.
    pub(super) authors: Vec<String>,
    labels: Vec<String>,
    /// The to-dos of GitLab, when they are shown in place of the list.
    todos: Option<Result<Vec<Todo>, SharedString>>,
    /// Tells the last question about the list from those before.
    ticket: u64,
    pub(super) said: Option<SharedString>,
    /// Issues of Linear and Jira, which are not of one repository.
    pub(super) tickets: Vec<Ticket>,
    pub(super) tickets_said: Option<SharedString>,
    /// The issue that is being moved, and the states it can be moved to.
    pub(super) moving: Option<(usize, Vec<String>)>,
}

/// A repository that is asked about: where it is, `gh` and `glab` there, and whose issues a fork shows.
type Asked = (PathBuf, Gh, Gh, Option<IssueSource>);

/// What the repository at one place lists with `filter`.
fn listed_at(
    gh: &Gh,
    glab: &Gh,
    filter: &Filter,
    (github, gitlab_listed): (bool, bool),
    vars: &hosted::Vars,
    source: Option<IssueSource>,
) -> Result<Listing, String> {
    let place = hosted::place(glab, vars);
    let gitlab = place
        .as_ref()
        .is_some_and(|place| place.provider == Provider::GitLab);
    if !(if gitlab { gitlab_listed } else { github }) {
        return Ok(Listing {
            gitlab,
            ..Listing::default()
        });
    }
    let Some(place) = place.filter(|_| gitlab) else {
        return list(gh, filter, source);
    };
    let (items, more) = item::listing(&place, filter).map_err(|error| clean(&error))?;
    let names = |asked: &str, key: &str| -> Vec<String> {
        let found = hosted::gitlab::get(&place, asked).unwrap_or_default();
        let found = found.as_array().into_iter().flatten();
        found
            .filter_map(|one| one[key].as_str().map(clean))
            .collect()
    };
    Ok(Listing {
        sources: None,
        items,
        more,
        filtered: true,
        gitlab: true,
        pages: None,
        authors: names("/members/all?per_page=100", "username"),
        labels: names("/labels?per_page=100", "name"),
    })
}

/// What all the repositories list, one after the other: the items with the repository of each, and what went wrong.
fn gathered(
    asked: Vec<Asked>,
    filter: &Filter,
    sources: (bool, bool),
    vars: &hosted::Vars,
) -> (Listing, Vec<(PathBuf, bool)>, Vec<String>) {
    let several = asked.len() > 1;
    let mut all = Listing::default();
    let mut homes = Vec::new();
    let mut problems = Vec::new();
    for (at, (directory, gh, glab, source)) in asked.into_iter().enumerate() {
        let listing = match listed_at(&gh, &glab, filter, sources, vars, source) {
            Ok(listing) => listing,
            Err(error) if several => {
                problems.push(format!("{}: {error}", folder_name(&directory)));
                continue;
            }
            Err(error) => {
                problems.push(error);
                continue;
            }
        };
        // What can be done that is not about one item is done for the first.
        if at == 0 {
            all.gitlab = listing.gitlab;
            all.sources = listing.sources;
        }
        homes.extend(
            listing
                .items
                .iter()
                .map(|_| (directory.clone(), listing.gitlab)),
        );
        all.items.extend(listing.items);
        all.more |= listing.more;
        all.filtered |= listing.filtered;
        all.pages = all.pages.max(listing.pages);
        all.authors.extend(listing.authors);
        all.labels.extend(listing.labels);
    }
    for names in [&mut all.authors, &mut all.labels] {
        names.sort();
        names.dedup();
    }
    (all, homes, problems)
}

pub(super) fn folder_name(directory: &std::path::Path) -> String {
    let name = directory.file_name().unwrap_or(directory.as_os_str());
    name.to_string_lossy().into_owned()
}

/// The widths of the columns of the list of GitHub; the title takes the rest.
const REPOSITORY_COLUMN: Pixels = px(96.);
const NUMBER_COLUMN: Pixels = px(72.);
const CHECKS_COLUMN: Pixels = px(96.);
const PEOPLE_COLUMN: Pixels = px(160.);
const STATE_COLUMN: Pixels = px(72.);
const MERGE_COLUMN: Pixels = px(160.);
const UPDATED_COLUMN: Pixels = px(88.);
const ACTIONS_COLUMN: Pixels = px(320.);
/// "Type / State" of a list of GitLab.
const TYPE_COLUMN: Pixels = px(120.);

/// The columns a list of the code hosts stands in, where it is all of one of them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Columns {
    GitHub,
    GitLab,
}

fn column(width: Pixels) -> Div {
    div().w(width).flex_none()
}

impl Workbench {
    /// The field that "Search this page" goes to.
    pub(super) fn tasks_search(&self) -> Option<Entity<InputState>> {
        let search = if self.linear_listed() {
            self.linear_search()
        } else if self.jira_listed() {
            self.jira_search()
        } else {
            self.review.search.as_ref().map(|(input, _)| input)
        };
        search.cloned()
    }

    /// Where the trackers are and what they are asked with: the environment, but in a test only what it says, so
    /// that no tracker of whoever runs it is asked.
    pub(super) fn tracker_variables(
        &self,
    ) -> impl Fn(&str) -> Option<String> + Send + 'static + use<> {
        crate::integrations::layered(self.said_variables(), self.kept())
    }

    /// The same without what the window keeps.
    pub(super) fn said_variables(
        &self,
    ) -> impl Fn(&str) -> Option<String> + Send + 'static + use<> {
        let said = self.review.variables.clone();
        move |name| {
            let value = if cfg!(test) || !said.is_empty() {
                said.iter()
                    .find(|(known, _)| known == name)
                    .map(|(_, value)| value.clone())
            } else {
                std::env::var(name).ok()
            };
            value.filter(|value| !value.is_empty())
        }
    }

    pub(super) fn toggle_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Tasks);
        self.review.open = None;
        self.review.gitlab = None;
        self.review.form = None;
        self.review.ticket = None;
        self.review.new_ticket = None;
        self.review.linear_form = None;
        self.review.prompt_form = None;
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay != Some(Overlay::Tasks) {
            return;
        }
        self.jira_field(window, cx);
        self.linear_field(window, cx);
        let Some(directory) = self.workspace().path.clone() else {
            self.tasks = Tasks {
                said: Some(tr("Choose a workspace of a repository first").into()),
                ..Tasks::default()
            };
            // The issues of the trackers are of no repository.
            self.ask_trackers(window, cx);
            return;
        };
        // Another repository is read from its first page.
        if self.tasks.repository.as_ref() != Some(&directory) {
            self.review.filter.page = 0;
        }
        self.search_field(window, cx);
        self.tasks = Tasks {
            repository: Some(directory),
            items: Vec::new(),
            said: Some(tr("Asking…").into()),
            ..Tasks::default()
        };
        self.ask_trackers(window, cx);
        self.list_tasks(window, cx);
    }

    /// Ask for the list of the repository anew; what is listed stays until the answer is there.
    pub(super) fn list_tasks(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        let ticket = self.next_id();
        self.tasks.ticket = ticket;
        let chosen = self.listed_repositories(&directory);
        let asked: Vec<Asked> = chosen
            .into_iter()
            .map(|at| {
                let source = self.issue_source(&at);
                (at.clone(), self.gh_at(at.clone()), self.glab_at(at), source)
            })
            .collect();
        let vars = self.forge_vars.clone();
        let filter = self.review.filter.clone();
        let plain = filter.is_plain() && filter.page == 0;
        let sources = self.settings.integrations.sources;
        let asking = cx.background_spawn(async move {
            gathered(asked, &filter, (sources.github, sources.gitlab), &vars)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                // Something else may be asked about by now.
                if this.tasks.ticket != ticket {
                    return;
                }
                let (listing, homes, problems) = found;
                this.tasks.said = if !problems.is_empty() {
                    Some(problems.join("\n").into())
                } else if listing.items.is_empty() {
                    Some(if plain {
                        tr("Nothing is open").into()
                    } else {
                        tr("Nothing matches").into()
                    })
                } else {
                    None
                };
                // After a failure another choice can still be made.
                this.tasks.filtered = listing.filtered || (!problems.is_empty() && !plain);
                this.tasks.items = listing.items;
                this.tasks.sources = listing.sources;
                this.tasks.homes = homes;
                this.tasks.more = listing.more;
                this.tasks.gitlab = listing.gitlab;
                this.tasks.pages = listing.pages;
                this.tasks.authors = listing.authors;
                this.tasks.labels = listing.labels;
                cx.notify();
            });
        })
        .detach();
    }

    /// The repositories whose tasks are listed: those chosen, or all of them as in Orca. With all, that of the
    /// workspace, at `directory`, comes first: what is not about one item is done for the first.
    fn listed_repositories(&self, directory: &std::path::Path) -> Vec<PathBuf> {
        if !self.review.repositories.is_empty() {
            return self.review.repositories.clone();
        }
        let own = self.sidebar.repository_of(Some(&directory.to_path_buf()));
        let others = self
            .all_repositories()
            .into_iter()
            .filter(|path| path != directory && own.as_ref() != Some(path));
        std::iter::once(directory.to_path_buf())
            .chain(others)
            .collect()
    }

    fn listed_repositories_count(&self) -> usize {
        self.tasks
            .repository
            .as_ref()
            .map_or(0, |directory| self.listed_repositories(directory).len())
    }

    /// The projects that are git repositories.
    fn all_repositories(&self) -> Vec<PathBuf> {
        self.sidebar
            .projects
            .iter()
            .filter(|project| !project.repository.folder)
            .map(|project| project.repository.path.clone())
            .collect()
    }

    /// The repository of the item at `index`.
    pub(super) fn item_home(&self, index: usize) -> Option<PathBuf> {
        let home = self.tasks.homes.get(index).map(|(home, _)| home.clone());
        home.or_else(|| self.tasks.repository.clone())
    }

    /// Whether the item at `index` is of GitLab.
    pub(super) fn gitlab_item(&self, index: usize) -> bool {
        let home = self.tasks.homes.get(index);
        home.map_or(self.tasks.gitlab, |(_, gitlab)| *gitlab)
    }

    /// Make the field that the list is searched with, when it is not there yet.
    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.search.is_some() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search (Enter)")));
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let text = input.read(cx).value().to_string();
                this.filter_tasks(|filter| filter.text = text, window, cx);
            }
        });
        self.review.search = Some((input, events));
    }

    /// Change the filter, and show the first page of what it lets through.
    pub(super) fn filter_tasks(
        &mut self,
        change: impl FnOnce(&mut Filter),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.review.filter);
        self.review.filter.page = 0;
        self.ask_page(window, cx);
    }

    /// Ask for the page that the filter names, in place of what is listed.
    pub(super) fn ask_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.tasks.items.clear();
        self.tasks.more = false;
        self.tasks.said = Some(tr("Asking…").into());
        self.list_tasks(window, cx);
        cx.notify();
    }

    fn filter_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let filter = &self.review.filter;
        let kinds = [
            ("kind-all", tr("All"), Kinds::All),
            (
                "kind-pulls",
                if self.tasks.gitlab {
                    tr("Merge requests")
                } else {
                    tr("Pull requests")
                },
                Kinds::Pulls,
            ),
            ("kind-issues", tr("Issues"), Kinds::Issues),
        ];
        let states = [
            ("state-open", tr("open"), State::Open),
            ("state-closed", tr("closed"), State::Closed),
            ("state-merged", tr("merged"), State::Merged),
            ("state-any", tr("any state"), State::Any),
        ];
        let whose = [
            ("whose-anyone", tr("Anyone"), Whose::Anyone),
            ("whose-mine", tr("Created by me"), Whose::Mine),
            ("whose-assigned", tr("Assigned to me"), Whose::AssignedToMe),
            (
                "whose-review",
                tr("Review requested"),
                Whose::ReviewRequested,
            ),
        ];
        let kinds = Self::chips(kinds, filter.kinds, |f, kinds| f.kinds = kinds, cx);
        let states = Self::chips(states, filter.state, |f, state| f.state = state, cx);
        let whose = Self::chips(
            whose,
            filter.whose,
            |f, whose| {
                f.whose = whose;
                // One reviewer at a time.
                if whose == Whose::ReviewRequested {
                    f.reviewer = None;
                }
            },
            cx,
        );
        self.tasks.filtered.then(|| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_4()
                        .child(kinds)
                        .child(states)
                        .child(whose),
                )
                .child(self.narrowing(cx))
                .children(
                    self.review
                        .search
                        .as_ref()
                        .map(|(input, _)| Input::new(input)),
                )
                .relative()
                .child(self.tour_anchor(TourTarget::TaskFilter))
        })
    }

    /// One choice of the filter: a button for each value, the chosen one filled.
    fn chips<T: Copy + PartialEq + 'static, const N: usize>(
        choices: [(&'static str, &'static str, T); N],
        chosen: T,
        set: fn(&mut Filter, T),
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(choices.map(|(id, label, value)| {
                button(id, label, value == chosen, cx).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.filter_tasks(|filter| set(filter, value), window, cx);
                    },
                ))
            }))
    }

    /// The buttons to the page before and after, when there is one.
    fn pages(&self, cx: &Context<Self>) -> Option<Div> {
        let page = self.review.filter.page;
        let shown = self.tasks.filtered && (page > 0 || self.tasks.more);
        if let Some(pages) = self.tasks.pages.filter(|pages| shown && *pages > 1) {
            return Some(self.numbered_pages(pages, cx));
        }
        let step = |id: &'static str, label: &'static str, to: Option<usize>| {
            button(id, label, false, cx)
                .when(to.is_none(), |button| button.opacity(0.4))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(to) = to {
                        this.review.filter.page = to;
                        this.ask_page(window, cx);
                    }
                }))
        };
        shown.then(|| {
            div()
                .flex()
                .flex_none()
                .justify_center()
                .items_center()
                .gap_3()
                .child(step("page-before", tr("Previous"), page.checked_sub(1)))
                .child(trf("Page {}", &[&(page + 1).to_string()]))
                .child(step(
                    "page-after",
                    tr("Next"),
                    self.tasks.more.then_some(page + 1),
                ))
        })
    }

    /// Ask where an issue can be moved to.
    fn offer_states(&self, index: usize, window: &Window, cx: &Context<Self>) {
        let Some(ticket) = self.tasks.tickets.get(index).cloned() else {
            return;
        };
        let env = self.tracker_variables();
        let asking =
            cx.background_spawn(async move { trackers::states(ticket.tracker, &ticket.key, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(states) => this.tasks.moving = Some((index, states)),
                    Err(error) => this.tasks.tickets_said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn move_ticket(&mut self, index: usize, state: String, window: &Window, cx: &Context<Self>) {
        self.tasks.moving = None;
        let Some(ticket) = self.tasks.tickets.get(index).cloned() else {
            return;
        };
        let env = self.tracker_variables();
        let moving = cx.background_spawn(async move {
            let wanted = trackers::Change::State(&state);
            trackers::change(ticket.tracker, &ticket.key, wanted, &env)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = moving.await;
            let _ = this.update_in(cx, |this, window, cx| match done {
                Ok(()) => this.ask_trackers(window, cx),
                Err(error) => {
                    this.tasks.tickets_said = Some(error.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Make a worktree for an issue of a tracker in the repository that is shown.
    pub(super) fn work_on_ticket(
        &mut self,
        ticket: Ticket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = self.sidebar.repository_of(self.tasks.repository.as_ref()) else {
            // Said where the list and the page of the issue are both shown.
            self.review.said = Some(tr("Choose a workspace of a repository first").into());
            cx.notify();
            return;
        };
        let change = Change::Create {
            repository: repository.clone(),
            wanted: NewWorktree {
                name: ticket.workspace_name(self.prefs.source_control.jira_key_casing),
                ..NewWorktree::default()
            },
        };
        let source = match ticket.tracker {
            Tracker::Linear => LinkSource::Linear,
            Tracker::Jira => LinkSource::Jira,
        };
        // What a tracker says of an issue of Linear is not to be trusted: only its key and address are given.
        let draft = match ticket.tracker {
            Tracker::Linear => format!("Linked Linear issue: {}\n{}\n", ticket.key, ticket.url),
            Tracker::Jira => ticket.url.clone(),
        };
        let link = Link {
            source,
            key: ticket.key,
            url: ticket.url,
        };
        if let Some(remote) = self.preferred_remote(&repository) {
            let title = ticket.title;
            let item = ForHost { link, title, draft };
            self.ask_host_item_from_page(remote, item, window, cx);
            return;
        }
        self.change(change, window, cx, |this, result, window, cx| {
            if let Ok(path) = result {
                this.overlay = None;
                this.note_link(path.clone(), link, window, cx);
                this.start_for_item(repository, path, draft, window, cx);
            }
        });
    }

    /// Leave the page, and ask in the dialog of a host for the workspace of `item`.
    fn ask_host_item_from_page(
        &mut self,
        remote: Remote,
        item: ForHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = None;
        self.ask_host_item(remote, item, window, cx);
    }

    /// Start a workspace made for a work item: the default agent in it, with `draft` typed and left unsent for the
    /// user to send. Without an agent the workspace starts alone.
    // As `launch-work-item-direct.ts` and `getLaunchableWorkItemDraftContent` of Orca
    // (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
    // licenses/orca-MIT.txt.
    pub(super) fn start_for_item(
        &mut self,
        repository: PathBuf,
        path: PathBuf,
        draft: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let launch = self
            .default_agent_name()
            .and_then(|name| self.launches().into_iter().find(|l| l.name == name));
        if launch.is_some() && !draft.is_empty() {
            self.sidebar.fork_draft = Some((path.clone(), draft));
        }
        self.start_worktree(repository, path, launch, None, window, cx);
    }

    /// Keep with a new workspace what it was made for, which its card says.
    pub(super) fn note_link(
        &mut self,
        path: PathBuf,
        link: Link,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let details = Details {
            links: vec![link],
            ..Details::default()
        };
        let change = Change::Details { path, details };
        // What fails is told by the list; the workspace is there all the same.
        self.change(change, window, cx, |_, _, _, _| {});
    }

    fn ticket_row(
        &self,
        index: usize,
        ticket: &Ticket,
        columns: &[jira::ListColumn],
        cx: &Context<Self>,
    ) -> Div {
        let button = |id: (&'static str, usize), label: SharedString| {
            div().id(id).px_2().cursor_pointer().child(label)
        };
        let url = ticket.url.clone();
        let (tracker, key, wanted) = (ticket.tracker, ticket.key.clone(), ticket.clone());
        let row = div()
            .debug_selector(move || format!("ticket-row-{index}"))
            .flex()
            .gap_3()
            .whitespace_nowrap()
            .child(
                div()
                    .opacity(0.6)
                    // Under its heading.
                    .when(tracker == Tracker::Jira, |key| {
                        key.flex_none().w(px(jira::ListColumn::Key.width()))
                    })
                    .child(ticket.key.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(ticket.title.clone()),
            )
            .children(
                (tracker == Tracker::Linear)
                    .then(|| self.linear_cells(ticket))
                    .into_iter()
                    .flatten(),
            )
            .children(jira::cells(columns, ticket))
            .children((tracker == Tracker::Jira).then(|| Self::jira_copy_menu(index, ticket, cx)))
            .child(
                button(("ticket-show", index), tr("Show").into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.open_ticket(tracker, key.clone(), window, cx);
                    },
                )),
            )
            .child(
                button(("ticket-open", index), tr("Open").into())
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .child(
                button(("ticket-work", index), tr("Workspace").into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.work_on_ticket(wanted.clone(), window, cx);
                    },
                )),
            )
            .children(self.can_send_to_bot().then(|| {
                let task = Task {
                    url: ticket.url.clone(),
                    key: Some(ticket.key.clone()),
                    key_said: tracker == Tracker::Linear,
                    title: ticket.title.clone(),
                };
                button(("ticket-send", index), tr("Send to bot…").into()).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_send_to_bot(task.clone(), window, cx);
                    },
                ))
            }))
            .child(button(("ticket-move", index), tr("Move").into()).on_click(
                cx.listener(move |this, _, window, cx| this.offer_states(index, window, cx)),
            ));
        let states = self.tasks.moving.as_ref().filter(|(at, _)| *at == index);
        let states = states.map(|(_, states)| {
            div()
                .flex()
                .flex_wrap()
                .pl_4()
                .children(states.iter().enumerate().map(|(n, state)| {
                    let state = state.clone();
                    button(("ticket-state", n), state.clone().into()).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.move_ticket(index, state.clone(), window, cx);
                        },
                    ))
                }))
        });
        div().flex().flex_col().child(row).children(states)
    }

    /// Make a worktree for an item; that of a pull request starts from its commits.
    fn work_on(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.tasks.items.get(index).cloned() else {
            return;
        };
        let Some(directory) = self.item_home(index) else {
            return;
        };
        let Some(repository) = self.sidebar.repository_of(Some(&directory)) else {
            self.tasks.said = Some(tr("Add this repository to orcxide first").into());
            cx.notify();
            return;
        };
        // On a host the dialog of that host asks the rest, and fetches what it starts from there.
        if let Some(remote) = self.preferred_remote(&repository)
            && item.kind != Kind::Run
        {
            let link = Link {
                source: if item.kind == Kind::Issue {
                    LinkSource::Issue
                } else {
                    LinkSource::Pull
                },
                key: format!("#{}", item.number),
                url: item.url.clone(),
            };
            let item = ForHost {
                draft: link.url.clone(),
                title: item.title,
                link,
            };
            self.ask_host_item_from_page(remote, item, window, cx);
            return;
        }
        let fetching = cx.background_spawn({
            let repository = repository.clone();
            let (kind, number) = (item.kind, item.number);
            async move {
                matches!(kind, Kind::Pull | Kind::MergeRequest)
                    .then(|| fetch_pull(&repository, kind, number))
                    .transpose()
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let start = fetching.await;
            let source = match item.kind {
                Kind::Issue => Some(LinkSource::Issue),
                Kind::Pull | Kind::MergeRequest | Kind::Review => Some(LinkSource::Pull),
                Kind::Run => None,
            };
            let link = source.map(|source| Link {
                source,
                key: format!("#{}", item.number),
                url: item.url.clone(),
            });
            let _ = this.update_in(cx, |this, window, cx| match start {
                Ok(start) => {
                    let wanted = NewWorktree {
                        name: item.workspace_name(),
                        start,
                        ..NewWorktree::default()
                    };
                    let change = Change::Create {
                        repository: repository.clone(),
                        wanted,
                    };
                    let draft = link.as_ref().map(|link| link.url.clone());
                    this.change(change, window, cx, |this, result, window, cx| {
                        if let Ok(path) = result {
                            this.overlay = None;
                            if let Some(link) = link {
                                this.note_issue(&path, Some(&link));
                                this.note_link(path.clone(), link, window, cx);
                            }
                            let draft = draft.unwrap_or_default();
                            this.start_for_item(repository, path, draft, window, cx);
                        }
                    });
                }
                Err(error) => {
                    this.tasks.said = Some(error.into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Ask what stands against a pull request, and tell the agent of the tab where to read it.
    fn send_feedback(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(number) = self.tasks.items.get(index).map(|item| item.number) else {
            return;
        };
        let Some(directory) = self.item_home(index) else {
            return;
        };
        self.tasks.said = Some(tr("Asking…").into());
        cx.notify();
        let gh = self.gh_at(directory);
        let asking = cx.background_spawn(async move { feedback(&gh, number) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match found {
                    Ok(report) => this.hand_over(number, &report, window, cx),
                    Err(error) => this.tasks.said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Write the report to a file, and put one line about it in the input of the agent. The text of others is not
    /// pasted into a terminal, where a line of it could run as a command.
    pub(super) fn hand_over(
        &mut self,
        number: u64,
        report: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab().is_none_or(|tab| tab.agent.is_none()) {
            self.tasks.said = Some(tr("Show the tab of an agent first").into());
            return;
        }
        let written = self.status_directory.clone().map(|directory| {
            let file = directory.join(format!("feedback-{number}.md"));
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&directory)
                .and_then(|()| {
                    fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&file)
                })
                .and_then(|mut open| open.write_all(report.as_bytes()))
                .map(|()| file)
        });
        let Some(Ok(file)) = written else {
            self.tasks.said = Some(tr("The report cannot be written").into());
            return;
        };
        let line = format!(
            "Read {} and address the failed checks and review comments in it. ",
            file.display()
        );
        let reader = self.reader(None);
        if let Some(view) = self.active_view()
            && !view.read(cx).paste_line(&reader, &line)
        {
            self.tasks.said =
                Some(tr("The agent cannot be given text without sending it right now").into());
            return;
        }
        self.overlay = None;
        self.focus_active(window, cx);
    }

    /// Show the to-dos of GitLab, or the list again.
    fn toggle_todos(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.tasks.todos.take().is_some() {
            return;
        }
        let Some(directory) = self.tasks.repository.clone() else {
            return;
        };
        self.tasks.todos = Some(Ok(Vec::new()));
        self.tasks.said = Some(tr("Asking…").into());
        let glab = self.glab_at(directory.clone());
        let vars = self.forge_vars.clone();
        let asking = cx.background_spawn(async move {
            let place = hosted::place(&glab, &vars)
                .ok_or_else(|| tr("the address of origin names no repository").to_owned())?;
            item::todos(&place).map_err(|error| clean(&error))
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                if this.tasks.repository.as_ref() != Some(&directory) || this.tasks.todos.is_none()
                {
                    return;
                }
                this.tasks.said = match &found {
                    Ok(todos) if todos.is_empty() => {
                        Some(tr("No pending todos. You’re all caught up!").into())
                    }
                    _ => None,
                };
                this.tasks.todos = Some(found.map_err(SharedString::from));
                cx.notify();
            });
        })
        .detach();
    }

    fn todo_row(&self, index: usize, todo: &Todo, cx: &Context<Self>) -> Div {
        let url = todo.url.clone();
        let at = todo.number.and_then(|number| {
            let merge_request = match todo.kind.as_str() {
                "MergeRequest" => true,
                "Issue" => false,
                _ => return None,
            };
            let at = Reference {
                merge_request,
                number,
            };
            Some((at, todo.project.clone(), self.tasks.repository.clone()?))
        });
        let number = at
            .as_ref()
            .map(|(at, ..)| format!("{}{}", at.mark(), at.number));
        div()
            .flex()
            .gap_3()
            .whitespace_nowrap()
            .child(div().opacity(0.6).child(todo.action.clone()))
            .child(todo.project.clone())
            .children(number)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(todo.title.clone()),
            )
            .child(div().opacity(0.6).child(todo.author.clone()))
            .child(div().opacity(0.6).child(todo.updated.clone()))
            .children(at.map(|(at, project, directory)| {
                div()
                    .id(("todo-show", index))
                    .debug_selector(move || format!("todo-show-{index}"))
                    .px_2()
                    .cursor_pointer()
                    .child(tr("Show"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let project = Some(project.clone());
                        this.open_gitlab(at, project, directory.clone(), window, cx);
                    }))
            }))
            .children((!url.is_empty()).then(|| {
                div()
                    .id(("todo-open", index))
                    .px_2()
                    .cursor_pointer()
                    .child(tr("Open"))
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }))
    }

    /// What is in the list: the items and the issues of the trackers, or the to-dos.
    fn task_list(&self, cx: &Context<Self>) -> Vec<Div> {
        if let Some(todos) = &self.tasks.todos {
            return match todos {
                Ok(todos) => todos
                    .iter()
                    .enumerate()
                    .map(|(index, todo)| self.todo_row(index, todo, cx))
                    .collect(),
                Err(problem) => vec![div().child(problem.clone())],
            };
        }
        let items = self.tasks.items.iter().enumerate();
        // Those of Jira may stand in the columns of a board.
        let board = self.review.jira.kept.board && self.jira_listed();
        let (mut jira, tickets): (Vec<_>, Vec<_>) = (self.tasks.tickets.iter().enumerate())
            .partition(|(_, ticket)| ticket.tracker == Tracker::Jira);
        if board {
            jira.clear();
        }
        let (by, up) = self.jira_order();
        jira.sort_by(|(_, a), (_, b)| {
            let order = jira::compare(by, a, b);
            if up { order } else { order.reverse() }
        });
        let heading = (!jira.is_empty()).then(|| self.jira_heading(cx));
        let columns = self.jira_columns_shown();
        let filter = &self.kept.view.linear_list.filter;
        let mut tickets = tickets;
        tickets.retain(|(_, ticket)| filter.keeps(ticket));
        // Those of Linear are shown a page at a time.
        let loaded = tickets.len();
        let page = (self.review.linear.page).min(loaded.div_ceil(PAGE).saturating_sub(1));
        let pages = self.linear_pages(loaded, cx);
        let in_columns = self.columns_of_hosts();
        let heading_of_hosts = in_columns.map(|columns| self.columns_heading(columns, cx));
        heading_of_hosts
            .into_iter()
            .chain(items.map(|(index, item)| self.task_row(index, item, in_columns, cx)))
            .chain(
                self.tasks
                    .tickets_said
                    .clone()
                    .map(|said| div().child(said)),
            )
            .chain(self.linear_grouped(
                tickets.into_iter().skip(page * PAGE).take(PAGE).collect(),
                |index, ticket| self.ticket_row(index, ticket, &[], cx),
                cx,
            ))
            .chain(pages)
            .chain(heading)
            .chain(
                jira.into_iter()
                    .map(|(index, ticket)| self.ticket_row(index, ticket, &columns, cx)),
            )
            .chain(board.then(|| self.jira_board(cx)))
            .collect()
    }

    pub(super) fn tasks_view(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(page) = &self.review.gitlab {
            return self.gitlab_view(page, cx);
        }
        if let Some(open) = &self.review.open {
            return self.item_view(open, cx);
        }
        if let Some(form) = &self.review.form {
            return self.form_view(form, cx);
        }
        if let Some(new) = &self.review.new_ticket {
            return self.new_ticket_view(new, cx);
        }
        if let Some(new) = &self.review.linear_form {
            return self.linear_project_view(new, cx);
        }
        if let Some(form) = &self.review.prompt_form {
            return self.prompt_form_view(form, cx);
        }
        if let Some(shown) = &self.review.ticket {
            return self.ticket_view(shown, cx);
        }
        if self.projects.shown {
            return self.projects_view(cx);
        }
        div()
            .id("tasks")
            .map(|page| Self::searched_page(page, cx))
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .text_sm()
            .child(Self::page_heading(
                tr("Tasks"),
                self.tasks.items.len() + self.tasks.tickets.len(),
                cx,
            ))
            .child(self.task_modes(cx))
            .children(
                self.issue_source_row(cx)
                    .filter(|_| self.tasks.todos.is_none()),
            )
            .children(self.filter_bar(cx).filter(|_| self.tasks.todos.is_none()))
            .children(
                self.tracker_presets(cx)
                    .filter(|_| self.tasks.todos.is_none()),
            )
            .children(self.linear_bar(cx).filter(|_| self.tasks.todos.is_none()))
            .children(self.jira_bar(cx).filter(|_| self.tasks.todos.is_none()))
            .child(self.new_buttons(cx))
            .children(self.review.said.clone())
            .children(self.tasks.said.clone().map(|said| {
                if self.tasks.items.is_empty() {
                    nothing(said, cx)
                } else {
                    div().child(said)
                }
            }))
            .child(
                div()
                    // Each page is read from its top.
                    .id(("task-list", self.review.filter.page))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.task_list(cx)),
            )
            .children(self.pages(cx).filter(|_| self.tasks.todos.is_none()))
            .into_any_element()
    }

    /// A new issue or pull request where the list is of GitHub, and a new issue of each tracker that is set up.
    fn new_buttons(&self, cx: &Context<Self>) -> Div {
        let elsewhere = |item: &Item| matches!(item.kind, Kind::MergeRequest | Kind::Review);
        let gitlab = self.tasks.gitlab;
        let offered =
            self.tasks.repository.is_some() && (gitlab || !self.tasks.items.iter().any(elsewhere));
        let todos = gitlab.then(|| {
            let chosen = self.tasks.todos.is_some();
            button("tasks-todos", tr("My Todos"), chosen, cx)
                .debug_selector(|| "tasks-todos".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.toggle_todos(window, cx)))
        });
        let proposed = if gitlab {
            tr("New merge request")
        } else {
            tr("New pull request")
        };
        let github = offered.then(|| {
            [
                button("new-issue", tr("New issue"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.new_item(false, window, cx))),
                button("new-pull", proposed, false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.new_item(true, window, cx))),
            ]
        });
        let env = self.tracker_variables();
        let trackers = [
            (Tracker::Linear, "new-linear", tr("New Linear issue")),
            (Tracker::Jira, "new-jira", tr("New Jira issue")),
        ];
        let trackers = trackers
            .into_iter()
            .filter(|(tracker, ..)| trackers::configured(*tracker, &env).is_ok())
            .map(|(tracker, id, label)| {
                button(id, label, false, cx).on_click(
                    cx.listener(move |this, _, window, cx| this.new_ticket(tracker, window, cx)),
                )
            });
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .children(todos)
            .children(trackers)
            .children(github.into_iter().flatten())
    }

    /// What shows a merge request or issue of GitLab in the window.
    fn gitlab_show(&self, index: usize, item: &Item, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let merge_request = match item.kind {
            Kind::MergeRequest => true,
            Kind::Issue if self.gitlab_item(index) => false,
            _ => return None,
        };
        let at = Reference {
            merge_request,
            number: item.number,
        };
        let directory = self.item_home(index)?;
        Some(
            div()
                .id(("task-show", index))
                .debug_selector(move || format!("task-show-{index}"))
                .px_2()
                .cursor_pointer()
                .child(tr("Show"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_gitlab(at, None, directory.clone(), window, cx);
                })),
        )
    }

    fn columns_of_hosts(&self) -> Option<Columns> {
        let of_gitlab = |(index, item): (usize, &Item)| match item.kind {
            Kind::MergeRequest | Kind::Review => true,
            Kind::Pull | Kind::Run => false,
            Kind::Issue => self.gitlab_item(index),
        };
        let mut items = self.tasks.items.iter().enumerate().map(of_gitlab);
        let first = items.next()?;
        if items.any(|other| other != first) {
            return None;
        }
        // Reviews are asked for on their own, and have no state or date to stand under a heading.
        let reviews = |item: &Item| item.kind == Kind::Review;
        if self.tasks.items.iter().any(reviews) {
            return None;
        }
        Some(if first {
            Columns::GitLab
        } else {
            Columns::GitHub
        })
    }

    /// The line that names the columns of the list, with the names of Orca.
    fn columns_heading(&self, columns: Columns, cx: &Context<Self>) -> Div {
        let named = |width: Pixels, name: &str| column(width).child(name.to_owned());
        let title = |name: &str| div().flex_1().min_w_0().child(name.to_owned());
        let heading = div()
            .debug_selector(move || match columns {
                Columns::GitHub => "task-heading".to_owned(),
                Columns::GitLab => "task-heading-gitlab".to_owned(),
            })
            .flex()
            .gap_3()
            .pb_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .whitespace_nowrap()
            .children((self.listed_repositories_count() > 1).then(|| column(REPOSITORY_COLUMN)))
            .child(named(NUMBER_COLUMN, tr("ID")));
        if columns == Columns::GitLab {
            return heading
                .child(title(tr("Title")))
                .child(named(TYPE_COLUMN, tr("Type / State")))
                .child(named(UPDATED_COLUMN, tr("Updated")))
                .child(column(ACTIONS_COLUMN));
        }
        let holds = |kind| self.tasks.items.iter().any(|item| item.kind == kind);
        let people = match (holds(Kind::Issue), holds(Kind::Pull)) {
            (true, false) => tr("Assignees").to_owned(),
            (false, true) => tr("Reviewers").to_owned(),
            _ => format!("{} / {}", tr("Assignees"), tr("Reviewers")),
        };
        // Orca lists one kind at a time; where both are listed, each row fills the columns of its kind.
        let (pulls, issues) = (holds(Kind::Pull), holds(Kind::Issue) || !holds(Kind::Pull));
        heading
            .child(title(tr("Title / Context")))
            .child(named(PEOPLE_COLUMN, &people))
            .children(pulls.then(|| named(CHECKS_COLUMN, tr("Checks"))))
            .children(pulls.then(|| named(MERGE_COLUMN, tr("Merge"))))
            .children(issues.then(|| named(STATE_COLUMN, tr("Status"))))
            .child(named(UPDATED_COLUMN, tr("Updated")))
            .child(column(ACTIONS_COLUMN))
    }

    fn task_row(
        &self,
        index: usize,
        item: &Item,
        in_columns: Option<Columns>,
        cx: &Context<Self>,
    ) -> Div {
        let number = item.number;
        let kind = match item.kind {
            Kind::Pull | Kind::Review => "PR",
            Kind::Issue => "Issue",
            Kind::Run => tr("Run"),
            Kind::MergeRequest => "MR",
        };
        let done = (!item.done.is_empty()).then(|| match item.done {
            "merged" => tr("merged"),
            _ => tr("closed"),
        });
        let repository = (self.listed_repositories_count() > 1)
            .then(|| self.item_home(index))
            .flatten()
            .map(|home| folder_name(&home));
        let number_said = div().opacity(0.6).child(format!("{kind} #{number}"));
        let title = div()
            .flex_1()
            .min_w_0()
            .child(div().truncate().child(item.title.clone()))
            .children(super::task_cells::context(item, cx));
        // The columns of GitHub have their own for merging.
        let actions = self.task_actions(index, item, in_columns != Some(Columns::GitHub), cx);
        let row = div().flex().gap_3().whitespace_nowrap();
        let mut cells = self.task_cells(index, item, cx).into_iter();
        if in_columns == Some(Columns::GitLab) {
            // `!` for a merge request and `#` for an issue, as GitLab names them.
            let sign = if item.kind == Kind::MergeRequest {
                '!'
            } else {
                '#'
            };
            let kind = if item.kind == Kind::MergeRequest {
                "MR"
            } else {
                tr("Issue")
            };
            let state = if item.done.is_empty() {
                "opened"
            } else {
                item.done
            };
            let updated = item.about.updated.map(|at| {
                super::automations::words::relative(at, jiff::Timestamp::now().as_second())
            });
            return row
                .children(repository.map(|name| {
                    column(REPOSITORY_COLUMN)
                        .truncate()
                        .opacity(0.6)
                        .child(name)
                }))
                .child(
                    column(NUMBER_COLUMN)
                        .opacity(0.6)
                        .child(format!("{sign}{number}")),
                )
                .child(title)
                .child(
                    column(TYPE_COLUMN)
                        .opacity(0.6)
                        .child(format!("{kind} · {state}")),
                )
                .child(column(UPDATED_COLUMN).opacity(0.6).children(updated))
                .child(column(ACTIONS_COLUMN).child(actions.flex_wrap().justify_end()));
        }
        if in_columns.is_none() {
            return row
                .children(repository.map(|name| div().opacity(0.6).child(name)))
                .child(number_said)
                .child(title)
                .children(done)
                .child(item.checks.name())
                .children(cells)
                .child(actions);
        }
        // Who it is given to, its state where that is changed from the row, and when it last changed.
        let people = cells.next();
        let state = (item.kind == Kind::Issue).then(|| cells.next()).flatten();
        let updated = cells.next();
        let holds = |kind| self.tasks.items.iter().any(|item| item.kind == kind);
        let (pulls, issues) = (holds(Kind::Pull), holds(Kind::Issue) || !holds(Kind::Pull));
        let merge = pulls.then(|| self.merge_cell(index, item, cx));
        // An issue says that it is closed in its own column, and a pull request in the one of merging.
        let state = state.or_else(|| {
            (item.kind != Kind::Pull).then(|| done.map(IntoElement::into_any_element))?
        });
        row.children(repository.map(|name| {
            column(REPOSITORY_COLUMN)
                .truncate()
                .opacity(0.6)
                .child(name)
        }))
        .child(column(NUMBER_COLUMN).child(number_said))
        .child(title)
        .child(column(PEOPLE_COLUMN).truncate().children(people))
        .children(pulls.then(|| column(CHECKS_COLUMN).child(item.checks.name())))
        .children(merge.map(|merge| column(MERGE_COLUMN).children(merge)))
        .children(issues.then(|| column(STATE_COLUMN).children(state)))
        .child(column(UPDATED_COLUMN).children(updated))
        .child(column(ACTIONS_COLUMN).child(actions.flex_wrap().justify_end()))
    }

    /// What can be done with the item of a row.
    fn task_actions(&self, index: usize, item: &Item, merging: bool, cx: &Context<Self>) -> Div {
        let button = |id: (&'static str, usize), label: &'static str| {
            div().id(id).px_2().cursor_pointer().child(label)
        };
        let url = item.url.clone();
        let pull = item.kind == Kind::Pull;
        let acts = [
            (("task-approve", index), Act::Approve, tr("Approve")),
            (("task-merge", index), Act::Merge(None), tr("Merge")),
            (("task-auto", index), Act::AutoMerge, tr("Auto-merge")),
        ];
        let acting = (pull && item.done.is_empty())
            .then(|| self.shown_target(index))
            .flatten();
        div()
            .flex()
            .gap_3()
            .children(
                (item.kind == Kind::Pull || (item.kind == Kind::Issue && !self.gitlab_item(index)))
                    .then(|| self.shown_target(index))
                    .flatten()
                    .map(|(target, directory)| {
                        button(("task-show", index), tr("Show")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.open_item(target.clone(), directory.clone(), window, cx);
                            },
                        ))
                    }),
            )
            .children(self.gitlab_show(index, item, cx))
            .child(
                button(("task-open", index), tr("Open"))
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .children((!matches!(item.kind, Kind::Run | Kind::Review)).then(|| {
                button(("task-work", index), tr("Workspace"))
                    .relative()
                    .children((index == 0).then(|| self.tour_anchor(TourTarget::TaskStart)))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.work_on(index, window, cx)),
                    )
            }))
            .children(
                (!matches!(item.kind, Kind::Run) && self.can_send_to_bot()).then(|| {
                    let task = Task {
                        url: item.url.clone(),
                        key: None,
                        key_said: false,
                        title: item.title.clone(),
                    };
                    button(("task-send", index), tr("Send to bot…")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.ask_send_to_bot(task.clone(), window, cx);
                        },
                    ))
                }),
            )
            .children(pull.then(|| {
                button(("task-feedback", index), tr("Send feedback")).on_click(
                    cx.listener(move |this, _, window, cx| this.send_feedback(index, window, cx)),
                )
            }))
            .children(acting.into_iter().flat_map(|(target, directory)| {
                let count = if merging { acts.len() } else { 1 };
                acts.into_iter().take(count).map(move |(id, how, label)| {
                    let (target, directory) = (target.clone(), directory.clone());
                    button(id, label).on_click(cx.listener(move |this, _, window, cx| {
                        this.act_on_pull(&target, how, directory.clone(), window, cx);
                    }))
                })
            }))
    }
}
