// The narrowing of the list of Jira follows Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/task-page/jira/Filters.tsx
//   src/renderer/src/components/task-page/jira/filters/TaskPageJiraSavedFilters.tsx
//   src/renderer/src/components/task-page/jira/filters/TaskPageJiraFavouriteFilters.tsx
//   src/renderer/src/components/task-page/jira/filters/TaskPageJiraStatusFilters.tsx
//   src/renderer/src/components/task-page/jira/listing/task-page-jira-text-fallback-notice.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The list of the issues of Jira: the search by text or JQL, the current sprint, the statuses, the project, the
//! saved filters, the favourites and the issues that have a workspace.

mod board;
mod columns;

use std::collections::BTreeMap;
use std::sync::LazyLock;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::github::jira_search::{self, Column, Favourite, Query, Rejection, Saved};
use crate::github::linear_browse;
use crate::github::trackers::Preset;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;
pub(in crate::workbench) use columns::{ListColumn, cells, compare};

/// What is kept of the narrowing over a restart.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::workbench) struct Kept {
    pub(in crate::workbench) search: String,
    pub(in crate::workbench) statuses: Vec<String>,
    pub(in crate::workbench) current_sprint: bool,
    /// The id and the key of the project.
    pub(in crate::workbench) project: Option<(String, String)>,
    pub(in crate::workbench) saved: Vec<Saved>,
    /// The id of the saved filter that is applied.
    pub(in crate::workbench) active: Option<String>,
    /// The issues stand in the columns of a board, not in the list.
    pub(in crate::workbench) board: bool,
    /// The order the user gave the columns of a project, by its key.
    pub(in crate::workbench) columns: BTreeMap<String, Vec<String>>,
    /// The columns of the list that were chosen, by what Orca calls them; none as long as nothing was.
    pub(in crate::workbench) shown: Option<Vec<String>>,
    /// What was chosen while a repository with a default project of its own was shown, by its path.
    pub(in crate::workbench) picks: BTreeMap<String, Pick>,
}

/// A project chosen over the default of a repository. It stands as long as the default does.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::workbench) struct Pick {
    /// The default it was chosen over.
    of: (String, String),
    project: Option<(String, String)>,
}

/// The favourites and whether some were left out, or what went wrong.
type Read = Result<(Vec<Favourite>, bool), String>;

/// The list of the favourites while it is open.
pub(in crate::workbench) enum Listed {
    Reading,
    Done(Read),
}

/// A saved filter that is being named.
struct Form {
    /// The id of the filter that is changed; a new one has none.
    id: Option<String>,
    name: Entity<InputState>,
    jql: Entity<InputState>,
}

#[derive(Default)]
pub(in crate::workbench) struct Jira {
    pub(in crate::workbench) kept: Kept,
    /// Only the issues that have a workspace are shown.
    pub(in crate::workbench) linked: bool,
    search: Option<(Entity<InputState>, Subscription)>,
    pub(in crate::workbench) rejection: Option<Rejection>,
    details: bool,
    /// The statuses that the view had, without a narrowing by status.
    pub(in crate::workbench) statuses: Vec<String>,
    /// The id, key and name of each project.
    pub(in crate::workbench) projects: Vec<(String, String, String)>,
    /// The favourite that is applied: its name and JQL.
    pub(in crate::workbench) favourite: Option<Favourite>,
    /// The favourites as they were read, while their list is open.
    pub(in crate::workbench) favourites: Option<Listed>,
    form: Option<Form>,
    /// The columns of the board of a project, by its key.
    pub(in crate::workbench) columns: Option<(String, Vec<Column>)>,
    pub(in crate::workbench) moving: Option<board::Move>,
    /// What the list was chosen to be sorted by, and whether upwards.
    order: Option<(columns::ListColumn, bool)>,
    /// Tells the last question about the issues from those before.
    asked: u64,
}

/// The key of an issue that a branch is named after, as `ab-1-fix-it` or `me/AB-1`.
fn key_of_branch(branch: &str, projects: &[(String, String, String)]) -> Option<String> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|/)([a-z][a-z0-9_]*)-(\d+)(?:$|[-_/])").expect("a pattern")
    });
    let found = KEY.captures(branch)?;
    let project = found[1].to_uppercase();
    projects
        .iter()
        .any(|(_, key, _)| *key == project)
        .then(|| format!("{project}-{}", &found[2]))
}

impl Workbench {
    /// The field that "Search this page" goes to.
    pub(super) fn jira_search(&self) -> Option<&Entity<InputState>> {
        self.review.jira.search.as_ref().map(|(input, _)| input)
    }

    /// Whether there is a Jira whose issues are listed.
    pub(in crate::workbench) fn jira_listed(&self) -> bool {
        self.settings.integrations.sources.jira
            && self.tracker_variables()("ORCXIDE_JIRA_API_TOKEN").is_some()
    }

    /// Whether the list of Jira is something other than a view.
    pub(super) const fn jira_narrowed(&self) -> bool {
        let jira = &self.review.jira;
        jira.linked || jira.favourite.is_some() || !jira.kept.search.is_empty()
    }

    /// The repository shown in Tasks and its default project of Jira, when it has one.
    fn jira_default(&self) -> Option<(String, (String, String))> {
        let shown = self.sidebar.repository_of(self.tasks.repository.as_ref())?;
        let mut projects = self.sidebar.projects.iter();
        let project = projects.find(|p| p.repository.path == shown)?;
        let default = project.repository.settings.jira_project.clone()?;
        let key = shown.display().to_string();
        Some((key, (default.id, default.key)))
    }

    /// The project whose issues are listed, as its id and key: what was chosen, or else the default of the
    /// repository shown. None lists all.
    pub(in crate::workbench) fn jira_project(&self) -> Option<(String, String)> {
        let kept = &self.review.jira.kept;
        let Some((repository, default)) = self.jira_default() else {
            return kept.project.clone();
        };
        match kept.picks.get(&repository) {
            Some(pick) if pick.of == default => pick.project.clone(),
            _ => Some(default),
        }
    }

    /// Keep the project that was chosen in Tasks.
    pub(in crate::workbench) fn keep_jira_project(&mut self, project: Option<(String, String)>) {
        let default = self.jira_default();
        let kept = &mut self.review.jira.kept;
        match default {
            Some((repository, of)) => {
                kept.picks.insert(repository, Pick { of, project });
            }
            None => kept.project = project,
        }
    }

    /// The query of what is shown.
    fn jira_query(&self) -> Query {
        let jira = &self.review.jira;
        let kept = &jira.kept;
        let saved = kept
            .saved
            .iter()
            .find(|one| Some(&one.id) == kept.active.as_ref());
        let exact = saved.is_some_and(|one| one.jql == kept.search);
        let search = jira
            .favourite
            .as_ref()
            .map_or_else(|| kept.search.clone(), |favourite| favourite.jql.clone());
        let only = jira.linked.then(|| {
            let branches = self
                .sidebar
                .projects
                .iter()
                .flat_map(|project| &project.worktrees)
                .filter_map(|worktree| worktree.branch.as_deref());
            let mut keys: Vec<String> = branches
                .filter_map(|branch| key_of_branch(branch, &jira.projects))
                .collect();
            keys.sort();
            keys.dedup();
            keys
        });
        Query {
            preset: self.review.preset,
            jql: jira.favourite.is_some() || exact,
            search,
            statuses: kept.statuses.clone(),
            current_sprint: kept.current_sprint,
            project: self.jira_project(),
            projects: jira
                .projects
                .iter()
                .map(|(_, key, _)| key.clone())
                .collect(),
            only,
            agile: self
                .jira_columns_shown()
                .into_iter()
                .any(columns::ListColumn::is_agile),
        }
    }

    /// Ask the trackers that are set up and shown for their issues.
    pub(in crate::workbench) fn ask_trackers(&mut self, window: &Window, cx: &Context<Self>) {
        let env = self.tracker_variables();
        let sources = self.settings.integrations.sources;
        let jira = self.jira_listed();
        let linear = self.linear_ask();
        let limit = self.linear_limit();
        // The keys of the workspaces are known by the projects, and so is a search by a number.
        let projects = jira && self.review.jira.projects.is_empty();
        self.review.jira.asked += 1;
        let asked = self.review.jira.asked;
        let query = self.jira_query();
        // A source that is not to be listed is asked nothing: it looks as if it had no token.
        let shown = move |name: &str| {
            let hidden = (!sources.linear && name == "ORCXIDE_LINEAR_API_KEY")
                || name == "ORCXIDE_JIRA_API_TOKEN";
            (!hidden).then(|| env(name)).flatten()
        };
        let env = self.tracker_variables();
        let projects = cx.background_spawn(async move {
            projects
                .then(|| jira_search::projects(&env))
                .and_then(Result::ok)
        });
        let env = self.tracker_variables();
        cx.spawn_in(window, async move |this, cx| {
            let projects = projects.await;
            let Ok(query) = this.update(cx, |this, _| match projects {
                Some(projects) => {
                    this.review.jira.projects = projects;
                    this.jira_query()
                }
                None => query,
            }) else {
                return;
            };
            let only_view = query.search.is_empty()
                && query.statuses.is_empty()
                && !this
                    .read_with(cx, |this, _| this.review.jira.linked)
                    .unwrap_or_default();
            let answered = cx
                .background_spawn(async move {
                    let linear = linear_browse::ask(&shown, &linear, limit);
                    let jira = jira.then(|| jira_search::list(&env, &query));
                    (linear, jira)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.review.jira.asked != asked {
                    return;
                }
                let (mut linear, jira) = answered;
                let mut errors = std::mem::take(&mut linear.errors);
                let mut tickets = this.take_linear(linear);
                this.review.jira.rejection = None;
                match jira {
                    Some(Ok(found)) => {
                        if only_view {
                            this.review.jira.statuses = jira_search::statuses(&found.tickets);
                        }
                        this.review.jira.rejection = found.rejection;
                        tickets.extend(found.tickets);
                    }
                    Some(Err(error)) => errors.push(error),
                    None => {}
                }
                this.tasks.tickets = tickets;
                this.tasks.tickets_said = (!errors.is_empty()).then(|| errors.join("\n").into());
                this.read_jira_columns(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Forget what was searched for and which filter was applied.
    fn forget_jira_filter(&mut self) {
        let jira = &mut self.review.jira;
        jira.kept.active = None;
        jira.favourite = None;
        jira.linked = false;
        jira.details = false;
    }

    /// Show a view again in place of a search, a filter or the workspaces.
    pub(super) fn leave_jira_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_jira_filter();
        self.set_jira_search(String::new(), window, cx);
    }

    fn set_jira_search(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((input, _)) = &self.review.jira.search {
            input.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
        }
        self.review.jira.kept.search = text;
        self.keep_jira(cx);
    }

    /// Ask anew after the narrowing changed.
    fn jira_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.keep_jira(cx);
        self.tasks.tickets.clear();
        self.tasks.moving = None;
        self.ask_trackers(window, cx);
        cx.notify();
    }

    /// Make the field of the search, when the list is of Jira.
    pub(in crate::workbench) fn jira_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.jira.search.is_some() || !self.jira_listed() {
            return;
        }
        let kept = self.review.jira.kept.search.clone();
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder(tr("Search issues or enter JQL, e.g. project = ABC"));
            input.set_value(kept, window, cx);
            input
        });
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let text = input.read(cx).value().trim().to_owned();
                this.search_jira(&text, window, cx);
            }
        });
        self.review.jira.search = Some((input, events));
    }

    pub(in crate::workbench) fn search_jira(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Enter on the text of the filter that is applied keeps it.
        let same = text == self.review.jira.kept.search;
        let linked = self.review.jira.linked;
        if !same {
            self.forget_jira_filter();
            self.review.jira.linked = linked;
        }
        self.review.jira.favourite = None;
        self.set_jira_search(text.to_owned(), window, cx);
        self.jira_changed(window, cx);
    }

    pub(super) fn linked_button(&self, cx: &Context<Self>) -> Stateful<Div> {
        button(
            "preset-linked",
            tr("Has Workspace"),
            self.review.jira.linked,
            cx,
        )
        .debug_selector(|| "preset-linked".to_owned())
        .on_click(cx.listener(|this, _, window, cx| {
            this.leave_jira_search(window, cx);
            this.review.jira.linked = true;
            this.jira_changed(window, cx);
        }))
    }

    pub(in crate::workbench) fn apply_saved_filter(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self.review.jira.kept.saved.iter().find(|one| one.id == id);
        let Some(filter) = saved.cloned() else {
            return;
        };
        self.forget_jira_filter();
        self.review.jira.kept.active = Some(filter.id);
        self.set_jira_search(filter.jql, window, cx);
        self.jira_changed(window, cx);
    }

    /// Open the form of a saved filter: of the one with `id`, or of a new one from what is searched for.
    pub(in crate::workbench) fn edit_saved_filter(
        &mut self,
        id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = &self.review.jira.kept;
        let there = kept.saved.iter().find(|one| Some(&one.id) == id.as_ref());
        let name = there.map_or_else(String::new, |one| one.name.clone());
        // The one that is applied takes what was since typed.
        let jql = match there {
            Some(one) if Some(&one.id) != kept.active.as_ref() => one.jql.clone(),
            _ => kept.search.clone(),
        };
        let mut field = |value: String, label: &'static str| {
            cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(tr(label));
                input.set_value(value, window, cx);
                input
            })
        };
        let name = field(name, "Name");
        let jql = field(jql, "JQL");
        name.update(cx, |input, cx| input.focus(window, cx));
        self.review.jira.form = Some(Form { id, name, jql });
        cx.notify();
    }

    pub(in crate::workbench) fn save_filter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &self.review.jira.form else {
            return;
        };
        let id = form.id.clone().unwrap_or_else(|| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            format!("filter-{}", now.map_or(0, |since| since.as_nanos()))
        });
        let filter = Saved {
            id: id.clone(),
            name: form.name.read(cx).value().to_string(),
            jql: form.jql.read(cx).value().to_string(),
        };
        if let Err(problem) = jira_search::save(&mut self.review.jira.kept.saved, filter) {
            self.tell(tr(problem), cx);
            return;
        }
        self.review.jira.form = None;
        // The one that is applied is searched for as it is now; a new one is only kept.
        if self.review.jira.kept.active.as_ref() == Some(&id) {
            self.apply_saved_filter(&id, window, cx);
        } else {
            self.keep_jira(cx);
            cx.notify();
        }
    }

    /// Ask before the saved filter with `id` is gone: its JQL is kept nowhere else.
    pub(in crate::workbench) fn ask_to_delete_filter(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self.review.jira.kept.saved.iter().find(|one| one.id == id);
        let Some(filter) = saved.cloned() else {
            return;
        };
        let title = trf("Delete the saved filter {}?", &[&filter.name]);
        let lines = vec![
            Line::Warning(tr("Its JQL is lost.").to_owned()),
            Line::Text(filter.jql),
        ];
        let choice = Choice::new("delete-filter", "Delete", true, move |this, _, cx| {
            let kept = &mut this.review.jira.kept;
            kept.saved.retain(|one| one.id != id);
            // The search stays: only its name is gone.
            if kept.active.as_ref() == Some(&id) {
                kept.active = None;
            }
            this.review.jira.form = None;
            this.keep_jira(cx);
            cx.notify();
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![choice], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Open the list of the favourites, or close it.
    pub(in crate::workbench) fn show_favourites(&mut self, cx: &mut Context<Self>) {
        let env = self.tracker_variables();
        self.review.jira.favourites = Some(Listed::Reading);
        let asking = cx.background_spawn(async move { jira_search::favourites(&env) });
        cx.spawn(async move |this, cx| {
            let found = asking.await;
            let _ = this.update(cx, |this, cx| {
                // It may have been closed by now.
                if this.review.jira.favourites.is_some() {
                    this.review.jira.favourites = Some(Listed::Done(found));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::workbench) fn apply_favourite(
        &mut self,
        favourite: Favourite,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_jira_search(window, cx);
        self.review.jira.favourite = Some(favourite);
        self.review.jira.favourites = None;
        self.jira_changed(window, cx);
    }

    fn jira_project_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let chosen = self.jira_project();
        let projects = self.review.jira.projects.clone();
        let label = chosen.as_ref().map_or_else(
            || tr("All Jira projects").to_owned(),
            |(_, key)| key.clone(),
        );
        let workbench = cx.weak_entity();
        Button::new("jira-project")
            .debug_selector(|| "jira-project".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let choice = |name: String, to: Option<(String, String)>| {
                    let workbench = workbench.clone();
                    PopupMenuItem::new(name)
                        .checked(to == chosen)
                        .on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.keep_jira_project(to.clone());
                                this.jira_changed(window, cx);
                            });
                        })
                };
                let all = choice(tr("All Jira projects").to_owned(), None);
                let menu = menu.scrollable(true).max_h(px(320.)).item(all);
                projects.iter().fold(menu, |menu, (id, key, name)| {
                    menu.item(choice(
                        format!("{key} {name}"),
                        Some((id.clone(), key.clone())),
                    ))
                })
            })
    }

    fn status_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let jira = &self.review.jira;
        let chosen = jira.kept.statuses.clone();
        let mut statuses = jira.statuses.clone();
        let missing: Vec<String> = chosen
            .iter()
            .filter(|name| !statuses.contains(name))
            .cloned()
            .collect();
        statuses.extend(missing);
        // Why no status can be chosen, in place of the list.
        let note = if jira.favourite.is_some() {
            Some(tr(
                "Clear the Jira favourite or choose a preset view to use status filters.",
            ))
        } else if !jira.kept.search.is_empty() {
            Some(tr(
                "Status filters apply to preset views. Clear the search to use them.",
            ))
        } else if statuses.is_empty() {
            Some(tr("No statuses are available for this view yet."))
        } else {
            None
        };
        let hint =
            tr("Statuses come from loaded issues. Clear statuses to discover others in this view.");
        let label = if chosen.is_empty() {
            tr("Status").to_owned()
        } else {
            format!("{} ({})", tr("Status"), chosen.len())
        };
        let workbench = cx.weak_entity();
        let preset: Preset = self.review.preset;
        let sprint = jira.kept.current_sprint;
        let project = self.jira_project();
        Button::new("jira-status")
            .debug_selector(|| "jira-status".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                if let Some(note) = note {
                    return menu.item(PopupMenuItem::new(note).disabled(true));
                }
                let change = |name: String, on: bool, to: Vec<String>, menu: PopupMenu| {
                    let workbench = workbench.clone();
                    menu.item(PopupMenuItem::new(name).checked(on).on_click(
                        move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.review.jira.kept.statuses.clone_from(&to);
                                this.jira_changed(window, cx);
                            });
                        },
                    ))
                };
                let menu = statuses.iter().fold(menu, |menu, name| {
                    let mut to = chosen.clone();
                    let on = to.contains(name);
                    if on {
                        to.retain(|one| one != name);
                    } else {
                        to.push(name.clone());
                    }
                    change(name.clone(), on, to, menu)
                });
                if chosen.is_empty() {
                    return menu.item(PopupMenuItem::new(hint).disabled(true));
                }
                let menu = change(tr("Clear statuses").to_owned(), false, Vec::new(), menu);
                let jql = jira_search::preset_jql(preset, &chosen, sprint, false);
                let jql = project.as_ref().map_or_else(
                    || jql.clone(),
                    |(id, _)| format!("project = \"{id}\" AND {jql}"),
                );
                let workbench = workbench.clone();
                menu.item(
                    PopupMenuItem::new(tr("Edit as JQL")).on_click(move |_, window, cx| {
                        let jql = jql.clone();
                        let _ = workbench.update(cx, |this, cx| {
                            this.review.jira.kept.statuses.clear();
                            this.forget_jira_filter();
                            this.set_jira_search(jql, window, cx);
                            this.jira_changed(window, cx);
                        });
                    }),
                )
            })
    }

    fn saved_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let kept = &self.review.jira.kept;
        let saved = kept.saved.clone();
        let active = kept.active.clone();
        let searched = !kept.search.is_empty();
        let label = saved
            .iter()
            .find(|one| Some(&one.id) == active.as_ref())
            .map_or_else(|| tr("Saved filters").to_owned(), |one| one.name.clone());
        let workbench = cx.weak_entity();
        Button::new("jira-saved")
            .debug_selector(|| "jira-saved".to_owned())
            .label(label)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_h(px(320.));
                for filter in &saved {
                    let on = Some(&filter.id) == active.as_ref();
                    let (of, id) = (workbench.clone(), filter.id.clone());
                    menu = menu.item(
                        PopupMenuItem::new(filter.name.clone())
                            .checked(on)
                            .on_click(move |_, window, cx| {
                                let _ = of.update(cx, |this, cx| {
                                    this.apply_saved_filter(&id, window, cx);
                                });
                            }),
                    );
                    let (of, id) = (workbench.clone(), filter.id.clone());
                    let edit = trf("Edit {}", &[&filter.name]);
                    menu = menu.item(PopupMenuItem::new(edit).on_click(move |_, window, cx| {
                        let _ = of.update(cx, |this, cx| {
                            this.edit_saved_filter(Some(id.clone()), window, cx);
                        });
                    }));
                }
                if saved.is_empty() {
                    let none = tr("No saved filters yet.");
                    menu = menu.item(PopupMenuItem::new(none).disabled(true));
                }
                let of = workbench.clone();
                menu.separator().item(
                    PopupMenuItem::new(tr("Save current filter"))
                        .disabled(!searched)
                        .on_click(move |_, window, cx| {
                            let _ = of.update(cx, |this, cx| {
                                this.edit_saved_filter(None, window, cx);
                            });
                        }),
                )
            })
    }

    fn favourite_list(&self, cx: &Context<Self>) -> Option<Div> {
        let read = self.review.jira.favourites.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let note = |text: String| div().text_color(muted).child(text).into_any_element();
        let rows: Vec<AnyElement> = match read {
            Listed::Reading => vec![note(tr("Loading favourites…").to_owned())],
            Listed::Done(Err(error)) => vec![note(error.clone())],
            Listed::Done(Ok((found, truncated))) => {
                let mut rows: Vec<AnyElement> = found
                    .iter()
                    .enumerate()
                    .map(|(number, favourite)| {
                        let favourite = favourite.clone();
                        Button::new(("jira-favourite", number))
                            .debug_selector(move || format!("jira-favourite-{number}"))
                            .ghost()
                            .xsmall()
                            .label(favourite.name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_favourite(favourite.clone(), window, cx);
                            }))
                            .into_any_element()
                    })
                    .collect();
                if found.is_empty() {
                    rows.push(note(tr("No Jira favourites found.").to_owned()));
                }
                if *truncated {
                    let more = tr(
                        "Some favourites could not be listed. Manage your favourites in Jira to narrow the list.",
                    );
                    rows.push(note(more.to_owned()));
                }
                rows
            }
        };
        Some(div().flex().flex_col().items_start().gap_1().children(rows))
    }

    fn filter_form(&self, cx: &Context<Self>) -> Option<Div> {
        let form = self.review.jira.form.as_ref()?;
        let title = if form.id.is_some() {
            tr("Edit Jira filter")
        } else {
            tr("Save Jira filter")
        };
        let delete = form.id.clone().map(|id| {
            button("jira-filter-delete", tr("Delete filter"), false, cx)
                .debug_selector(|| "jira-filter-delete".to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_to_delete_filter(id.clone(), window, cx);
                }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .max_w(px(520.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Give this JQL query a name for quick access.")),
                )
                .child(Input::new(&form.name))
                .child(Input::new(&form.jql))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button(
                                "jira-filter-save",
                                if form.id.is_some() {
                                    tr("Update filter")
                                } else {
                                    tr("Save filter")
                                },
                                true,
                                cx,
                            )
                            .debug_selector(|| "jira-filter-save".to_owned())
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.save_filter(window, cx);
                                },
                            )),
                        )
                        .child(
                            button("jira-filter-cancel", tr("Cancel"), false, cx).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.review.jira.form = None;
                                    cx.notify();
                                }),
                            ),
                        )
                        .children(delete),
                ),
        )
    }

    /// What is said when Jira refused the search as JQL.
    fn rejection_note(&self, cx: &Context<Self>) -> Option<Div> {
        let rejection = self.review.jira.rejection.as_ref()?;
        let shown = rejection.likely_typo || self.review.jira.details;
        let reason =
            (shown && !rejection.reason.is_empty()).then(|| div().child(rejection.reason.clone()));
        let more = (!shown && !rejection.reason.is_empty()).then(|| {
            Button::new("jira-details")
                .ghost()
                .xsmall()
                .label(tr("Details"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.review.jira.details = true;
                    cx.notify();
                }))
        });
        Some(
            div()
                .debug_selector(|| "jira-rejection".to_owned())
                .flex()
                .flex_col()
                .items_start()
                .text_color(cx.theme().muted_foreground)
                .child(tr(
                    "Showing text matches. Jira couldn't run this search as JQL.",
                ))
                .children(reason)
                .children(more),
        )
    }

    /// The buttons that show the issues as a list or as a board.
    fn view_buttons(&self, cx: &Context<Self>) -> [Stateful<Div>; 2] {
        let board = self.review.jira.kept.board;
        [
            ("jira-list", "List", false),
            ("jira-board-view", "Board", true),
        ]
        .map(|(id, label, wanted)| {
            button(id, tr(label), board == wanted, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.review.jira.kept.board = wanted;
                    this.keep_jira(cx);
                    this.read_jira_columns(cx);
                    cx.notify();
                }))
        })
    }

    /// The narrowing of the list of Jira, when one is set up.
    pub(super) fn jira_bar(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.jira_listed() {
            return None;
        }
        let jira = &self.review.jira;
        let linked = jira.linked;
        let sprint = button(
            "jira-sprint",
            tr("Current sprint"),
            jira.kept.current_sprint,
            cx,
        )
        .debug_selector(|| "jira-sprint".to_owned())
        .on_click(cx.listener(|this, _, window, cx| {
            let kept = &mut this.review.jira.kept;
            kept.current_sprint = !kept.current_sprint;
            this.jira_changed(window, cx);
        }));
        let favourites = button(
            "jira-favourites",
            jira.favourite.as_ref().map_or_else(
                || tr("Jira favourites").to_owned(),
                |favourite| favourite.name.clone(),
            ),
            jira.favourite.is_some(),
            cx,
        )
        .debug_selector(|| "jira-favourites".to_owned())
        .on_click(cx.listener(|this, _, window, cx| {
            if this.review.jira.favourites.take().is_some() {
                cx.notify();
            } else if this.review.jira.favourite.is_some() {
                this.leave_jira_search(window, cx);
                this.jira_changed(window, cx);
            } else {
                this.show_favourites(cx);
            }
        }));
        let clear = (!jira.kept.search.is_empty()).then(|| {
            Button::new("jira-clear")
                .debug_selector(|| "jira-clear".to_owned())
                .ghost()
                .xsmall()
                .label(tr("Clear search"))
                .on_click(cx.listener(|this, _, window, cx| {
                    let linked = this.review.jira.linked;
                    this.leave_jira_search(window, cx);
                    this.review.jira.linked = linked;
                    this.jira_changed(window, cx);
                }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child("Jira")
                        .children(self.view_buttons(cx))
                        .child(self.linked_button(cx))
                        .when(!linked, |row| {
                            row.child(self.jira_project_menu(cx))
                                .child(sprint)
                                .child(self.status_menu(cx))
                        })
                        .child(self.saved_menu(cx))
                        .child(favourites)
                        .children(
                            jira.search.as_ref().map(|(input, _)| {
                                div().w(px(360.)).child(Input::new(input).small())
                            }),
                        )
                        .children(clear),
                )
                .children(self.favourite_list(cx))
                .children(self.filter_form(cx))
                .children(self.rejection_note(cx)),
        )
    }
}
