// What a workspace card shows, the choices for it and their words, and the lanes of pull requests, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/worktree/row-display/card-properties.ts
//   src/shared/workspace-view/workspace-view-options.ts
//   src/shared/workspace-view/workspace-pr-groups.ts
//   src/renderer/src/components/sidebar/workspace-card/metadata/WorktreeCardMetaBadges.tsx
// The notes as a mark with a card over it, at commit ac959917b:
//   src/renderer/src/components/sidebar/workspace-card/details/WorktreeCardHoverContent.tsx
// The three designs of a card, at commit 219953a35e:
//   src/renderer/src/components/sidebar/workspace-card/template/default-workspace-card.json
//   src/renderer/src/components/sidebar/workspace-card/surface/WorktreeCardStatusSlot.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A row of the list of workspaces, and the pull requests of their branches.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Link, LinkSource, Project, Status, Worktree};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Workbench;
use super::agent_menu::AgentRow;
use super::details::name_of;
use super::listing::{Entry, GroupBy, Head, PrGroup, lineage_key};
use super::sidebar::{avatar_of, small};
use crate::config::{CardStyle, PrRefresh};
use crate::dashboard::Review;
use crate::github::branch::State as Checked;
use crate::github::hosted::{self, Provider};
use crate::i18n::{tr, trf};
use crate::status::Status as Work;

/// Whether the pull requests of a repository that were `asked` about this long ago are to be asked about again. On
/// the way back to the window the usual interval counts whatever was chosen, as in Orca.
// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/source-control/hosted-review/review-refresh-policy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
fn pulls_due(asked: Option<Duration>, cadence: PrRefresh, returned: bool) -> bool {
    let Some(age) = asked else {
        return true;
    };
    let factor = if returned { Some(1) } else { cadence.factor() };
    factor.is_some_and(|factor| age >= PULLS_EVERY * factor)
}

/// What Orca calls this computer on a card (`getExecutionHostLabel`).
const LOCAL_HOST: &str = "Local Linux";

/// The host of a workspace, told where the list shows the workspaces of more than one.
pub(super) fn host_badge(selector: String, name: SharedString, cx: &App) -> AnyElement {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex_none()
        .max_w(px(112.))
        .truncate()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(name)
        .into_any_element()
}

/// How long the pull requests of a repository are taken to be as they were.
const PULLS_EVERY: Duration = Duration::from_secs(120);

/// How much of a workspace its card says.
/// Which folders of a sparse checkout are there, looked for again after a while: cards are drawn often.
#[derive(Default)]
pub(super) struct Sparse(RefCell<HashMap<PathBuf, Looked>>);

/// When the folders of a worktree were looked for, and what was found.
type Looked = (Instant, Option<Rc<[String]>>);

impl Sparse {
    fn folders(&self, worktree: &Path) -> Option<Rc<[String]>> {
        let mut known = self.0.borrow_mut();
        if let Some((looked, folders)) = known.get(worktree)
            && looked.elapsed() < Duration::from_secs(5)
        {
            return folders.clone();
        }
        let folders = orcxide_core::checked_out_folders(worktree).map(Rc::from);
        known.insert(worktree.to_owned(), (Instant::now(), folders.clone()));
        folders
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Layout {
    #[default]
    Detailed,
    Compact,
}

impl Layout {
    pub(super) const ALL: [Self; 2] = [Self::Detailed, Self::Compact];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Detailed => "Detailed",
            Self::Compact => "Compact",
        }
    }
}

/// One of the things under "Show properties".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Property {
    Issue,
    Linear,
    Jira,
    Pull,
    Notes,
    Ports,
    Agents,
    Automation,
    Host,
    /// The branch of a card of the two newer designs, which leave it out unless asked.
    Branch,
}

impl Property {
    pub(super) const ALL: [Self; 9] = [
        Self::Issue,
        Self::Linear,
        Self::Jira,
        Self::Pull,
        Self::Notes,
        Self::Ports,
        Self::Agents,
        Self::Automation,
        Self::Host,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Issue => "GitHub ticket",
            Self::Linear => "Linear issue",
            Self::Jira => "Jira issue",
            Self::Pull => "PR/MR link",
            Self::Notes => "Notes",
            Self::Ports => "Ports",
            Self::Agents => "Agent activity",
            Self::Automation => "Automation",
            Self::Host => "Host",
            Self::Branch => "Branch name",
        }
    }
}

/// How the cards are drawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Cards {
    pub(super) layout: Layout,
    pub(super) shown: BTreeSet<Property>,
    /// The second line of a "PR focused" card.
    pub(super) details_row: bool,
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            layout: Layout::Detailed,
            shown: BTreeSet::from(Property::ALL),
            details_row: true,
        }
    }
}

impl Cards {
    /// A layout comes with its properties: all of them, or none until asked for.
    pub(super) fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
        self.shown = match layout {
            Layout::Detailed => BTreeSet::from(Property::ALL),
            Layout::Compact => BTreeSet::new(),
        };
    }

    pub(super) fn shows(&self, property: Property) -> bool {
        self.shown.contains(&property)
    }

    pub(super) fn toggle(&mut self, property: Property) {
        if !self.shown.remove(&property) {
            self.shown.insert(property);
        }
    }
}

/// What the status lane of a "PR focused" card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    Status(Work),
    /// The pull request, in place of a status that asks for nothing.
    Review,
    Sleeping,
    Branch,
    Nothing,
}

const fn lane(status: Option<Work>, pull: bool, sleeping: bool, branch: bool) -> Lane {
    match status {
        Some(busy @ (Work::Working | Work::Waiting | Work::Failed)) => Lane::Status(busy),
        _ if pull => Lane::Review,
        _ if sleeping => Lane::Sleeping,
        Some(quiet) => Lane::Status(quiet),
        None if branch => Lane::Branch,
        None => Lane::Nothing,
    }
}

/// A pull request of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pull {
    number: u64,
    title: String,
    url: String,
    group: PrGroup,
    /// What it is, when it is not simply open.
    state: Option<&'static str>,
    /// Of GitLab, where it is a merge request.
    merge_request: bool,
    /// What the worst of its checks came to; asked of the other forges than GitHub only.
    checks: Option<Checked>,
}

/// "PR #12 · Draft ✓".
fn pull_words(pull: &Pull) -> String {
    let words = if pull.merge_request {
        "MR !{}"
    } else {
        "PR #{}"
    };
    let mut text = trf(words, &[&pull.number.to_string()]);
    if let Some(state) = pull.state {
        text = format!("{text} · {}", tr(state));
    }
    if let Some(checks) = pull.checks {
        text = format!("{text} {}", mark(checks));
    }
    text
}

/// The pull request of each branch in the answer of `gh pr list`, the newest first there. An open one counts before
/// those that are over; one from a fork is not of the branch here, however that is called.
fn pulls(answer: &Value) -> HashMap<String, Pull> {
    let mut found: HashMap<String, Pull> = HashMap::new();
    for item in answer.as_array().into_iter().flatten() {
        let (Some(branch), Some(number), Some(url)) = (
            item["headRefName"].as_str(),
            item["number"].as_u64(),
            item["url"].as_str(),
        ) else {
            continue;
        };
        if item["isCrossRepository"].as_bool() == Some(true) {
            continue;
        }
        let (group, state) = match item["state"].as_str() {
            Some("MERGED") => (PrGroup::Done, Some("Merged")),
            Some("CLOSED") => (PrGroup::Closed, Some("Closed")),
            _ if item["isDraft"].as_bool() == Some(true) => (PrGroup::InProgress, Some("Draft")),
            _ => (PrGroup::InReview, None),
        };
        let open = |pull: &Pull| matches!(pull.group, PrGroup::InReview | PrGroup::InProgress);
        let pull = Pull {
            number,
            title: item["title"].as_str().unwrap_or_default().to_owned(),
            url: url.to_owned(),
            group,
            state,
            merge_request: false,
            checks: None,
        };
        if found
            .get(branch)
            .is_none_or(|known| !open(known) && open(&pull))
        {
            found.insert(branch.to_owned(), pull);
        }
    }
    found
}

/// The same of another forge, with the checks of the open ones of the branches in `shown`.
fn hosted_pulls(place: &hosted::Place, shown: &[String]) -> Result<HashMap<String, Pull>, String> {
    let merge_request = place.provider == Provider::GitLab;
    let found = hosted::by_branch(place.reviews(None)?);
    Ok(found
        .into_iter()
        .map(|(branch, found)| {
            let (group, state) = match found.state {
                "MERGED" => (PrGroup::Done, Some("Merged")),
                "CLOSED" => (PrGroup::Closed, Some("Closed")),
                _ if found.draft => (PrGroup::InProgress, Some("Draft")),
                _ => (PrGroup::InReview, None),
            };
            let asked = found.state == "OPEN" && shown.contains(&branch);
            let checks = asked
                .then(|| place.checks(&found).ok())
                .flatten()
                .and_then(|checks| hosted::worst(&checks));
            let pull = Pull {
                number: found.number,
                title: found.title,
                url: found.url,
                group,
                state,
                merge_request,
                checks,
            };
            (branch, pull)
        })
        .collect())
}

/// The mark of what checks came to.
const fn mark(checks: Checked) -> &'static str {
    match checks {
        Checked::Failed => "✗",
        Checked::Running => "●",
        Checked::Cancelled | Checked::Neutral => "○",
        Checked::Passed => "✓",
    }
}

/// What the forges said of the repositories.
#[derive(Default)]
pub(super) struct Pulls {
    of: HashMap<PathBuf, HashMap<String, Pull>>,
    asked: HashMap<PathBuf, Instant>,
    /// The pull requests that terminals showed, while they are asked about.
    pub(super) shown: super::pull_links::Watched,
}

impl Pulls {
    fn get(&self, repository: &Path, worktree: &Worktree) -> Option<&Pull> {
        self.of.get(repository)?.get(worktree.branch.as_ref()?)
    }
}

impl Workbench {
    /// The lane of the pull request of the workspace of `path`.
    pub(super) fn pr_group(&self, path: &Path) -> PrGroup {
        let found = self.sidebar.projects.iter().find_map(|project| {
            let worktree = project.worktrees.iter().find(|w| w.path == path)?;
            self.pulls.get(&project.repository.path, worktree)
        });
        found.map_or(PrGroup::InProgress, |pull| pull.group)
    }

    /// The number and the state of the pull request of a branch.
    pub(super) fn review_of(
        &self,
        repository: &Path,
        worktree: &Worktree,
    ) -> Option<(u64, Review)> {
        let pull = self.pulls.get(repository, worktree)?;
        let state = match (pull.group, pull.state) {
            (PrGroup::Done, _) => Review::Merged,
            (PrGroup::Closed, _) => Review::Closed,
            (_, Some("Draft")) => Review::Draft,
            _ => Review::Open,
        };
        Some((pull.number, state))
    }

    /// The pull request of the workspace of `path`, as a mark on the row of a thread that opens it.
    pub(super) fn thread_review(
        &self,
        row: &str,
        number: usize,
        path: &Path,
    ) -> Option<AnyElement> {
        let pull = self.sidebar.projects.iter().find_map(|project| {
            // The primary checkout is on the branch that others start from, so no pull request is its own.
            let mut others = project.worktrees.iter().skip(1);
            let worktree = others.find(|w| w.path == path)?;
            self.pulls.get(&project.repository.path, worktree)
        })?;
        let words = if pull.merge_request {
            "MR !{}"
        } else {
            "PR #{}"
        };
        let mut text = trf(words, &[&pull.number.to_string()]);
        if let Some(state) = pull.state {
            text = format!("{text} · {}", tr(state));
        }
        let (selector, url) = (format!("{row}-review-{number}"), pull.url.clone());
        let mark = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_none()
            .cursor_pointer()
            .child(text)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            });
        Some(mark.into_any_element())
    }

    /// The number and the title of the pull request of a branch.
    pub(super) fn pull_title(&self, repository: &Path, worktree: &Worktree) -> Option<String> {
        let pull = self.pulls.get(repository, worktree)?;
        Some(format!("#{} {}", pull.number, pull.title))
    }

    /// Ask GitHub about the pull requests of the repositories, when the list shows them.
    pub(super) fn look_up_pulls(&mut self, cx: &Context<Self>) {
        self.ask_due_pulls(false, cx);
    }

    /// As [`Self::look_up_pulls`]; `returned` says that the window was just come back to.
    pub(super) fn ask_due_pulls(&mut self, returned: bool, cx: &Context<Self>) {
        let view = &self.kept.view;
        let wanted = view.cards.shows(Property::Pull)
            || view.list.group_by == GroupBy::Pr
            || self.unified() && !view.unified.hide_reviews;
        if self.sidebar.hidden || !wanted {
            return;
        }
        let due: Vec<PathBuf> = self
            .sidebar
            .projects
            .iter()
            .map(|project| project.repository.path.clone())
            .filter(|repository| {
                let asked = self.pulls.asked.get(repository);
                let cadence = self.prefs.source_control.pr_auto_refresh;
                pulls_due(asked.map(Instant::elapsed), cadence, returned)
            })
            // Without a remote there is nobody to ask.
            .filter(|repository| {
                std::fs::read_to_string(repository.join(".git/config"))
                    .is_ok_and(|config| config.contains("[remote "))
            })
            .collect();
        for repository in due {
            self.ask_pulls(repository, cx);
        }
    }

    fn ask_pulls(&mut self, repository: PathBuf, cx: &Context<Self>) {
        self.pulls.asked.insert(repository.clone(), Instant::now());
        let gh = self.gh_at(repository.clone());
        let glab = self.glab_at(repository.clone());
        let vars = self.forge_vars.clone();
        // The branches that have a card.
        let shown: Vec<String> = self
            .sidebar
            .projects
            .iter()
            .filter(|project| project.repository.path == repository)
            .flat_map(|project| project.worktrees.iter().skip(1))
            .filter_map(|worktree| worktree.branch.clone())
            .collect();
        let branches = shown.clone();
        let answer = cx.background_spawn(async move {
            if let Some(place) = hosted::place(&glab, &vars) {
                return hosted_pulls(&place, &shown);
            }
            let answer = gh.json(&[
                "pr",
                "list",
                "--state",
                "all",
                "--limit",
                "100",
                "--json",
                "number,title,state,isDraft,headRefName,url,isCrossRepository",
            ])?;
            Ok(pulls(&answer))
        });
        cx.spawn(async move |this, cx| {
            // Without a way to ask, the cards say nothing of it.
            let Ok(found) = answer.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                // As in Orca, a pull request of a workspace counts as made however it was.
                let of_workspaces = found.iter().filter(|(branch, _)| branches.contains(branch));
                Self::count_pulls(of_workspaces.map(|(_, pull)| pull.url.as_str()), cx);
                this.pulls.of.insert(repository, found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask anew, as one was just made.
    pub(super) fn pulls_changed(&mut self, cx: &Context<Self>) {
        self.pulls.asked.clear();
        self.look_up_pulls(cx);
    }

    /// The row of a workspace under `head`.
    pub(super) fn workspace_row(
        &self,
        entry: Entry,
        head: Head,
        shown: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        // Each step of nesting moves a row in.
        let depth = f32::from(u8::try_from(entry.depth.min(8)).unwrap_or(8));
        let row = self
            .workspace_card(entry, head, shown, "workspace", cx)
            .mr_2()
            .ml(px(14.0_f32.mul_add(depth, 8.)));
        let project = &self.sidebar.projects[entry.project];
        let path = &project.worktrees[entry.place].path;
        Self::draggable_workspace(row, path, cx)
            .context_menu(Self::row_menu(path.clone(), cx))
            .into_any_element()
    }

    /// What the card of a workspace says and does, in the list and on the board.
    pub(super) fn workspace_card(
        &self,
        entry: Entry,
        head: Head,
        shown: bool,
        kind: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Entry {
            project: number,
            place,
            children,
            ..
        } = entry;
        let project = &self.sidebar.projects[number];
        let worktree = &project.worktrees[place];
        let details = project.details.get(&worktree.path);
        let mut name = name_of(project, worktree);
        // A column of the board says it itself.
        if let Some(details) = details
            && kind == "workspace"
            && self.prefs.board.column(details.status) != Status::default()
        {
            name = format!("{name} [{}]", self.prefs.board.name_of(details.status));
        }
        let pinned = details.is_some_and(|d| d.pinned);
        let status = self
            .agent_status(&worktree.path)
            .max(self.status_elsewhere(&worktree.path, cx));
        let edited = worktree.path.clone();
        let path = worktree.path.clone();
        let repository = project.repository.path.clone();
        let removed = worktree.path.clone();
        let muted = cx.theme().muted_foreground;
        let id = number * 1000 + place;
        // The one among the pinned is another row where it is listed twice.
        let again = self.prefs.keep_pinned_in_lists && head == Head::Pinned;
        let id = id + usize::from(again) * 1_000_000_000;
        let style = self.prefs.card_style;
        let compact = style == CardStyle::Classic && self.kept.view.cards.layout == Layout::Compact;
        let (lead, trailing) = self.status_marks(entry, project, status, id, cx);
        let read_dimmed = style == CardStyle::PrFocused && !self.is_unread(&worktree.path);
        // The newer designs keep their marks on the title row when there is no second line.
        let (lines, title_marks) = self.card_lines(entry, project, head, &name, cx);
        div()
            .id(("worktree", id))
            .debug_selector(move || format!("{kind}-{number}-{place}"))
            .flex()
            .items_center()
            .gap_1()
            .flex_none()
            .min_h(px(if compact { 28. } else { 38. }))
            .px_2()
            .py_1()
            .rounded_lg()
            .cursor_pointer()
            .when(shown, |row| row.bg(cx.theme().sidebar_accent))
            .when(self.is_picked(&worktree.path), |row| {
                row.bg(cx.theme().sidebar_accent)
                    .border_1()
                    .border_color(cx.theme().primary)
            })
            .map(|row| Self::takes_tabs(row, path.clone(), cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.click_workspace(&path, event.modifiers(), window, cx);
            }))
            .children((children > 0).then(|| self.lineage_toggle(id, &worktree.path, children, cx)))
            .children(lead)
            .children(pinned.then(|| Icon::new(IconName::Pin).size_3().text_color(muted)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .when(self.is_unread(&worktree.path), |name| {
                                name.font_weight(FontWeight::BOLD)
                            })
                            .when(read_dimmed, |name| name.text_color(muted))
                            .child(name),
                    )
                    .children(lines),
            )
            .children(title_marks)
            .children(trailing)
            .children(self.unnamed_mark(id, &worktree.path, cx))
            .children(self.cache_mark(&worktree.path, cx))
            .children(self.window_marker(&worktree.path, cx))
            .children(
                self.age_of(&worktree.path)
                    .map(|age| div().text_xs().text_color(muted).child(age)),
            )
            .child(
                small(("edit", id), IconName::Ellipsis)
                    .text_color(muted)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.edit_details(edited.clone(), window, cx);
                    })),
            )
            // The primary checkout cannot be removed.
            .when(place > 0, |row| {
                row.child(Self::remove_button(id, repository, removed, cx))
            })
    }

    /// The marks of the status of a card: before its name, and after it.
    fn status_marks(
        &self,
        entry: Entry,
        project: &Project,
        status: Option<Work>,
        id: usize,
        cx: &Context<Self>,
    ) -> (Option<AnyElement>, Vec<AnyElement>) {
        let worktree = &project.worktrees[entry.place];
        let mark = status.map(|status| crate::look::status_mark(status, cx));
        match self.prefs.card_style {
            CardStyle::Classic => (mark, Vec::new()),
            CardStyle::PrFocused => {
                let branch = !project.repository.folder && worktree.branch.is_some();
                let lane = self.lane_mark(entry, project, status, branch, id, cx);
                (lane, Vec::new())
            }
            // Without a lane, the status stands at the end of the title, after the pull request.
            CardStyle::Minimal => {
                let pull = self.card_pull(entry, project);
                let pull = pull.filter(|_| self.kept.view.cards.shows(Property::Pull));
                let review = pull.map(|pull| self.review_mark(entry, pull, &worktree.path, cx));
                (None, review.into_iter().chain(mark).collect())
            }
        }
    }

    /// The mark of a row with workspaces nested under it, which folds them away.
    fn lineage_toggle(
        &self,
        id: usize,
        path: &Path,
        children: usize,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let key = lineage_key(path);
        let closed = self.kept.view.list.folded.contains(&key);
        let label = match (closed, children) {
            (true, 1) => trf("Show {} child workspace", &["1"]),
            (true, more) => trf("Show {} child workspaces", &[&more.to_string()]),
            (false, 1) => trf("Hide {} child workspace", &["1"]),
            (false, more) => trf("Hide {} child workspaces", &[&more.to_string()]),
        };
        let mark = if closed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        div()
            .id(("lineage", id))
            .debug_selector(move || format!("lineage-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .rounded_sm()
            .cursor_pointer()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(mark).size_3())
            .children(closed.then(|| children.to_string()))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Not also a click on the row, which goes to the workspace.
                cx.stop_propagation();
                this.toggle_fold(key.clone(), cx);
            }))
    }

    /// The lines of a card under its `name`, and the marks that go beside the name when no line holds them.
    fn card_lines(
        &self,
        entry: Entry,
        project: &Project,
        head: Head,
        name: &str,
        cx: &Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let cards = &self.kept.view.cards;
        let style = self.prefs.card_style;
        let classic = style == CardStyle::Classic;
        let detailed = !classic || cards.layout == Layout::Detailed;
        let worktree = &project.worktrees[entry.place];
        let muted = cx.theme().muted_foreground;
        let line = |text: String| {
            div()
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let mut lines = Vec::new();
        let mut beside = Vec::new();
        // Under another heading than that of its repository, it says which that is.
        let elsewhere = !matches!(head, Head::Project(_)) || entry.foreign;
        let of = elsewhere.then(|| project.repository.name.clone());
        let checkout = !project.repository.folder && !worktree.bare;
        let branch = checkout.then(|| {
            let branch = worktree.branch.clone();
            branch.unwrap_or_else(|| tr("detached HEAD").to_owned())
        });
        let branch = branch.filter(|branch| {
            if classic {
                detailed
            } else {
                // The newer designs leave the branch out unless asked, and never say the name twice. A detached
                // HEAD is told about all the same.
                worktree.branch.is_none() || cards.shows(Property::Branch) && branch != name
            }
        });
        let of: Vec<String> = of.into_iter().chain(branch).collect();
        let said = (!of.is_empty()).then(|| of.join(" · "));
        let ports = cards.shows(Property::Ports);
        if classic {
            lines.extend(said.map(line));
            lines.extend(self.badges(entry, project, cx));
        } else {
            // The host, the clone itself and the like stand beside the name.
            beside.extend(self.kind_marks(entry, project, cx));
            let mut marks = self.linked_marks(entry, project, true, cx);
            let agents = (style == CardStyle::Minimal && cards.shows(Property::Agents))
                .then(|| self.agent_stack(entry, &worktree.path, cx))
                .flatten();
            // One line holds them all, and there is none for the marks alone.
            let second = (said.is_some() || agents.is_some())
                && (style == CardStyle::Minimal || cards.details_row);
            if second {
                let words = said.map(line);
                let row = div().flex().items_center().gap_2().text_xs();
                let row = row.text_color(muted).children(words).children(agents);
                lines.push(row.children(marks).into_any_element());
            } else {
                beside.append(&mut marks);
            }
        }
        // The ports are a mark of their own, as on Orca's card.
        lines.extend(self.usage.line(&worktree.path, false, detailed).map(line));
        if ports {
            lines.extend(self.port_mark(entry, &worktree.path, cx));
        }
        let folded =
            style == CardStyle::Minimal && !self.sidebar.unfolded_agents.contains(&worktree.path);
        if cards.shows(Property::Agents) && !folded {
            lines.extend(self.agent_lines(entry, &worktree.path, cx));
        }
        (lines, beside)
    }

    /// The status lane of a "PR focused" card.
    fn lane_mark(
        &self,
        entry: Entry,
        project: &Project,
        status: Option<Work>,
        branch: bool,
        id: usize,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let path = &project.worktrees[entry.place].path;
        let pull = self.card_pull(entry, project);
        let open = self
            .workspaces
            .iter()
            .any(|w| w.path.as_deref() == Some(path.as_path()) && !w.tabs.is_empty());
        let muted = cx.theme().muted_foreground;
        let what = lane(status, pull.is_some(), !open, branch);
        let mark = match what {
            Lane::Status(status) => crate::look::status_mark(status, cx),
            Lane::Review => return pull.map(|pull| self.review_mark(entry, pull, path, cx)),
            Lane::Sleeping => Icon::new(IconName::Moon)
                .size_3p5()
                .text_color(muted)
                .into_any_element(),
            Lane::Branch => Icon::new(IconName::GitBranch)
                .size_3p5()
                .text_color(muted)
                .into_any_element(),
            Lane::Nothing => return None,
        };
        let selector = format!("lane-{id}");
        Some(
            div()
                .debug_selector(move || selector)
                .flex_none()
                .child(mark)
                .into_any_element(),
        )
    }

    /// The pull request of a card. The primary checkout is on the branch that others start from, so none is its own.
    fn card_pull<'a>(&'a self, entry: Entry, project: &Project) -> Option<&'a Pull> {
        let worktree = &project.worktrees[entry.place];
        self.pulls
            .get(&project.repository.path, worktree)
            .filter(|_| entry.place > 0)
    }

    /// A pull request as its icon, in the color of where it stands.
    fn review_mark(
        &self,
        entry: Entry,
        pull: &Pull,
        path: &Path,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = entry.project * 1000 + entry.place;
        let color = match pull.group {
            PrGroup::Done => crate::look::git_color('R', cx),
            PrGroup::Closed => crate::look::git_color('D', cx),
            _ if pull.state.is_some() => cx.theme().muted_foreground,
            _ => crate::look::git_color('A', cx),
        };
        let said = SharedString::from(pull_words(pull));
        let (selector, url) = (format!("pull-{id}"), pull.url.clone());
        let mark = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_none()
            .cursor_pointer()
            .child(
                Icon::new(IconName::GitPullRequest)
                    .size_3p5()
                    .text_color(color),
            )
            .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            });
        self.with_seen_in(format!("pull-seen-{id}"), path, &pull.url, mark, cx)
    }

    /// The agents of a "Minimal" card folded into one mark for each, which a click unfolds into their lines.
    fn agent_stack(&self, entry: Entry, path: &Path, cx: &Context<Self>) -> Option<AnyElement> {
        let workspace = self
            .workspaces
            .iter()
            .find(|w| w.path.as_deref() == Some(path))?;
        let workers = self.worker_sessions();
        let marks: Vec<AnyElement> = workspace
            .tabs
            .iter()
            .filter(|tab| {
                (tab.agent.is_some()
                    || tab.status.is_some()
                    || self.sidebar.children.contains_key(&tab.id))
                    && !self.is_worker(tab, &workers)
                    && !self.sidebar.dismissed.contains(&tab.id)
            })
            .map(|tab| {
                tab.status.map_or_else(
                    || Icon::new(IconName::Bot).size_3().into_any_element(),
                    |status| crate::look::work_mark(status, tab.status_file.as_deref(), cx),
                )
            })
            .collect();
        if marks.is_empty() {
            return None;
        }
        let id = entry.project * 1000 + entry.place;
        let open = self.sidebar.unfolded_agents.contains(path);
        let path = path.to_owned();
        let said = SharedString::from(if open {
            tr("Hide agents")
        } else {
            tr("Show agents")
        });
        Some(
            div()
                .id(("agent-stack", id))
                .debug_selector(move || format!("agent-stack-{id}"))
                .flex()
                .items_center()
                .gap_0p5()
                .cursor_pointer()
                .children(marks)
                .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.sidebar.unfolded_agents.remove(&path) {
                        this.sidebar.unfolded_agents.insert(path.clone());
                    }
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    /// The pull request and the issues of the workspace in front, each with what is said under it and its address.
    pub(super) fn linked_pages(&self) -> Vec<(String, String, String)> {
        let Some(path) = self.workspace().path.as_deref() else {
            return Vec::new();
        };
        let mut pages = Vec::new();
        for project in &self.sidebar.projects {
            let at = project.worktrees.iter().position(|w| w.path == path);
            let Some(place) = at else {
                continue;
            };
            let worktree = &project.worktrees[place];
            let pull = self.pulls.get(&project.repository.path, worktree);
            if let Some(pull) = pull.filter(|_| place > 0) {
                let mark = if pull.merge_request { '!' } else { '#' };
                let detail = format!("{mark}{}", pull.number);
                pages.push((pull.title.clone(), detail, pull.url.clone()));
            }
            let details = project.details.get(path);
            for link in details.map_or_default(|d| d.links.as_slice()) {
                if !pages.iter().any(|(_, _, url)| *url == link.url) {
                    pages.push((link.key.clone(), link.url.clone(), link.url.clone()));
                }
            }
        }
        pages
    }

    /// The marks of what a workspace is: its host, the clone itself, only partly checked out, or not to be told about.
    fn kind_marks(&self, entry: Entry, project: &Project, cx: &App) -> Vec<AnyElement> {
        let worktree = &project.worktrees[entry.place];
        let id = entry.project * 1000 + entry.place;
        let detailed = self.prefs.card_style != CardStyle::Classic
            || self.kept.view.cards.layout == Layout::Detailed;
        let mark = |name: &str, icon: IconName, said: String| {
            let selector = format!("{name}-{id}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .child(Icon::new(icon).xsmall())
                .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
                .into_any_element()
        };
        let mut marks = Vec::new();
        if self.kept.view.cards.shows(Property::Host) && self.spans_hosts(&project.repository.path)
        {
            marks.push(host_badge(format!("card-host-{id}"), LOCAL_HOST.into(), cx));
        }
        if detailed && entry.place == 0 && !project.repository.folder {
            let said = tr("Primary worktree (original clone directory)").to_owned();
            marks.push(mark("primary", IconName::House, said));
        }
        let sparse = (detailed && !project.repository.folder)
            .then(|| self.sidebar.sparse.folders(&worktree.path))
            .flatten();
        if let Some(folders) = sparse {
            let mut said =
                tr("Partial checkout. Files outside these paths are not on disk.").to_owned();
            let shown = folders
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if folders.len() > 4 {
                let more = (folders.len() - 4).to_string();
                said = format!("{said}\n{}", trf("{}, +{} more", &[&shown, &more]));
            } else if !shown.is_empty() {
                said = format!("{said}\n{shown}");
            }
            marks.push(mark("sparse", IconName::FolderMinus, said));
        }
        if project.details.get(&worktree.path).is_some_and(|d| d.muted) {
            let said = tr("Notifications muted").to_owned();
            marks.push(mark("muted", IconName::BellOff, said));
        }
        marks
    }

    /// The issue, the pull request and where the workspace was made, each a mark on one line, as on a "Classic"
    /// card.
    fn badges(&self, entry: Entry, project: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let mut badges = self.kind_marks(entry, project, cx);
        badges.extend(self.linked_marks(entry, project, false, cx));
        (!badges.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .children(badges)
                .into_any_element()
        })
    }

    /// The marks of what is linked to a workspace and of what made it. `iconic` ones are the icons of the newer
    /// designs, which show the pull request elsewhere.
    fn linked_marks(
        &self,
        entry: Entry,
        project: &Project,
        iconic: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let cards = &self.kept.view.cards;
        let worktree = &project.worktrees[entry.place];
        let details = project.details.get(&worktree.path);
        let id = entry.project * 1000 + entry.place;
        let links = details.map_or_default(|d| d.links.as_slice());
        let links = links.iter().filter(|link| {
            cards.shows(match link.source {
                LinkSource::Issue => Property::Issue,
                LinkSource::Pull => Property::Pull,
                LinkSource::Linear => Property::Linear,
                LinkSource::Jira => Property::Jira,
            })
        });
        let pull = self
            .card_pull(entry, project)
            .filter(|_| iconic || cards.shows(Property::Pull));
        let badge = |selector: String, text: String, url: String, source: LinkSource| {
            let id = SharedString::from(selector.clone());
            let said = SharedString::from(text.clone());
            let icon = match source {
                LinkSource::Pull => IconName::GitPullRequest,
                _ => IconName::CircleDot,
            };
            div()
                .id(id)
                .debug_selector(move || selector)
                .cursor_pointer()
                .map(|mark| {
                    if iconic {
                        mark.child(Icon::new(icon).xsmall())
                            .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
                    } else {
                        mark.child(text)
                    }
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
        };
        let mut badges = Vec::new();
        if let Some(pull) = pull.filter(|_| !iconic) {
            let text = pull_words(pull);
            let mark = badge(
                format!("pull-{id}"),
                text,
                pull.url.clone(),
                LinkSource::Pull,
            );
            let card = format!("pull-seen-{id}");
            badges.push(self.with_seen_in(card, &worktree.path, &pull.url, mark, cx));
        }
        // A pull request that GitHub tells of says more than the one that was noted when the workspace was made.
        let told = |link: &&Link| {
            pull.is_some_and(|pull| link.source == LinkSource::Pull && pull.url == link.url)
        };
        for (at, link) in links.filter(|link| !told(link)).enumerate() {
            let selector = format!("link-{id}-{at}");
            let mark = badge(selector, link.key.clone(), link.url.clone(), link.source);
            let card = format!("link-seen-{id}-{at}");
            badges.push(self.with_seen_in(card, &worktree.path, &link.url, mark, cx));
        }
        let comment = details.and_then(|d| d.comment.clone());
        if let Some(comment) =
            comment.filter(|c| cards.shows(Property::Notes) && !c.trim().is_empty())
        {
            badges.push(Self::notes_mark(id, &worktree.path, comment, cx));
        }
        if let Some(bot) = self
            .sections()
            .bots
            .then(|| self.bot_over(&worktree.path))
            .flatten()
        {
            let selector = format!("made-by-{id}");
            let named = SharedString::from(trf("Made by {}", &[&bot.name]));
            badges.push(
                div()
                    .id(("made-by", id))
                    .debug_selector(move || selector)
                    .tooltip(move |window, cx| Tooltip::new(named.clone()).build(window, cx))
                    .child(avatar_of(bot, px(14.)).text_size(px(9.)))
                    .into_any_element(),
            );
        }
        if cards.shows(Property::Automation) && details.is_some_and(|d| d.from_automation) {
            badges.push(Icon::new(IconName::Clock).xsmall().into_any_element());
        }
        if details.is_some_and(|d| d.from_cli) {
            badges.push(
                Icon::new(IconName::SquareTerminal)
                    .xsmall()
                    .into_any_element(),
            );
        }
        badges
    }

    /// The mark of the notes of a workspace, with a card over it that shows them as Markdown and edits them.
    fn notes_mark(id: usize, path: &Path, comment: String, cx: &Context<Self>) -> AnyElement {
        let selector = format!("notes-{id}");
        let mark = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .child(Icon::default().path("icons/sticky-note.svg").xsmall());
        let (workbench, path) = (cx.weak_entity(), path.to_path_buf());
        HoverCard::new(("notes-card", id))
            .trigger(mark)
            .content(move |_, _, _| {
                let (workbench, path) = (workbench.clone(), path.clone());
                let edit = Button::new("edit-notes")
                    .ghost()
                    .xsmall()
                    .icon(Icon::default().path("icons/pencil.svg"))
                    .tooltip(tr("Edit notes"))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        workbench
                            .update(cx, |this, cx| this.edit_details(path.clone(), window, cx))
                            .ok();
                    });
                div()
                    .w(px(320.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    // Not also a click on the row under the card.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(tr("Notes"))
                            .child(edit),
                    )
                    .child(
                        div()
                            .id("notes-text")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(TextView::markdown("notes", comment.clone()).selectable(true)),
                    )
            })
            .into_any_element()
    }

    /// A line for each tab of the workspace with an agent, which shows that tab.
    fn agent_lines(&self, entry: Entry, path: &Path, cx: &Context<Self>) -> Vec<AnyElement> {
        let workspace = self
            .workspaces
            .iter()
            .find(|w| w.path.as_deref() == Some(path));
        let tabs = workspace
            .into_iter()
            .flat_map(|w| w.tabs.iter().enumerate());
        let workers = self.worker_sessions();
        tabs.filter(|(_, tab)| {
            let has = tab.agent.is_some()
                || tab.status.is_some()
                || self.sidebar.children.contains_key(&tab.id);
            has && !self.is_worker(tab, &workers) && !self.sidebar.dismissed.contains(&tab.id)
        })
        .flat_map(|(index, tab)| {
            let id = (entry.project * 1000 + entry.place) * 100 + index;
            let below = self.child_lines(tab, id, path, cx);
            let path = path.to_owned();
            let (workbench, at, agent) = (cx.weak_entity(), path.clone(), tab.id);
            let row =
                div()
                    .id(("card-agent", id))
                    .debug_selector(move || format!("card-agent-{id}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .cursor_pointer()
                    .children(tab.status.map(|status| {
                        crate::look::work_mark(status, tab.status_file.as_deref(), cx)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(self.tab_title(tab, index, cx)),
                    )
                    .children(
                        tab.status
                            .and_then(|status| {
                                crate::monitoring::while_working(status, tab.status_file.as_deref())
                            })
                            .map(|name| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(name)
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.show_workspace(Some(path.clone()), window, cx);
                        this.show_tab(index, window, cx);
                    }))
                    .context_menu(move |menu, window, cx| {
                        let row = AgentRow::Tab(agent);
                        Self::agent_menu(&workbench, &at, row, menu, window, cx)
                    })
                    .into_any_element();
            std::iter::once(row).chain(below)
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pull_requests_are_asked_about_less_often_or_only_on_demand() {
        use std::time::Duration;

        use super::{PrRefresh, pulls_due};
        let age = |seconds| Some(Duration::from_secs(seconds));
        assert!(pulls_due(None, PrRefresh::Off, false));
        assert!(pulls_due(age(120), PrRefresh::Default, false));
        assert!(!pulls_due(age(599), PrRefresh::Reduced, false));
        assert!(pulls_due(age(600), PrRefresh::Reduced, false));
        assert!(!pulls_due(age(100_000), PrRefresh::Off, false));
        // Coming back to the window reads what is older than the usual interval, in every case.
        assert!(pulls_due(age(120), PrRefresh::Off, true));
        assert!(!pulls_due(age(119), PrRefresh::Off, true));
    }
    #[test]
    fn the_lane_gives_a_pull_request_the_place_of_a_quiet_status() {
        use super::{Lane, Work, lane};
        assert_eq!(
            lane(Some(Work::Waiting), true, false, true),
            Lane::Status(Work::Waiting)
        );
        assert_eq!(lane(Some(Work::Done), true, false, true), Lane::Review);
        assert_eq!(lane(None, true, true, true), Lane::Review);
        assert_eq!(lane(None, false, true, true), Lane::Sleeping);
        assert_eq!(
            lane(Some(Work::Done), false, false, true),
            Lane::Status(Work::Done)
        );
        assert_eq!(lane(None, false, false, true), Lane::Branch);
        assert_eq!(lane(None, false, false, false), Lane::Nothing);
    }
    use serde_json::json;

    use super::{Cards, Checked, Layout, PrGroup, Property, hosted, hosted_pulls, pulls};
    use crate::github::Gh;

    #[test]
    fn a_branch_has_its_open_pull_request_or_else_the_newest() {
        let item = |number: u64, branch: &str, state: &str, draft: bool, fork: bool| {
            json!({"number": number, "headRefName": branch, "state": state, "isDraft": draft,
                "isCrossRepository": fork, "url": "u"})
        };
        let found = pulls(&json!([
            item(9, "a", "CLOSED", false, false),
            item(8, "a", "OPEN", true, false),
            item(7, "b", "MERGED", false, false),
            item(6, "b", "CLOSED", false, false),
            item(5, "c", "OPEN", false, true),
        ]));
        let of = |branch: &str| found.get(branch).map(|p| (p.number, p.group, p.state));
        assert_eq!(of("a"), Some((8, PrGroup::InProgress, Some("Draft"))));
        assert_eq!(of("b"), Some((7, PrGroup::Done, Some("Merged"))));
        assert_eq!(of("c"), None);
    }

    #[test]
    fn a_layout_comes_with_its_properties() {
        let mut cards = Cards::default();
        assert!(Property::ALL.into_iter().all(|p| cards.shows(p)));
        cards.set_layout(Layout::Compact);
        assert!(cards.shown.is_empty());
        cards.toggle(Property::Ports);
        assert!(cards.shows(Property::Ports));
        cards.set_layout(Layout::Detailed);
        assert_eq!(cards, Cards::default());
    }

    #[test]
    fn the_cards_of_a_gitlab_say_the_merge_request_and_how_its_pipeline_went() {
        let root = std::env::temp_dir().join(format!("orcxide-card-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        for arguments in [
            &["init", "-q"][..],
            &["remote", "add", "origin", "git@gitlab.test:g/n.git"],
        ] {
            let git = std::process::Command::new("git")
                .args(arguments)
                .current_dir(&root)
                .status();
            assert!(git.expect("git").success());
        }
        std::fs::write(
            root.join("glab"),
            r#"case "$*" in
  *"merge_requests?state=all"*) echo '[{"iid":5,"title":"Ours","state":"opened","source_branch":"topic",
    "web_url":"https://gitlab.test/g/n/-/merge_requests/5"}]' ;;
  *merge_requests/5) echo '{"head_pipeline":{"id":1,"status":"failed"}}' ;;
  *) echo '[]' ;;
esac"#,
        )
        .expect("script");
        let glab = Gh::glab(
            &["sh".to_owned(), root.join("glab").display().to_string()],
            root.clone(),
        );
        let place = hosted::place(&glab, &hosted::Vars::only([])).expect("GitLab");
        let found = hosted_pulls(&place, &["topic".to_owned()]).expect("listed");
        let pull = &found["topic"];
        assert_eq!((pull.number, pull.merge_request), (5, true));
        assert_eq!(pull.checks, Some(Checked::Failed));
        let _ = std::fs::remove_dir_all(&root);
    }
}
