// Which workspaces the sidebar lists, in which groups and in what order, follows Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/workspace-view/workspace-view-options.ts
//   src/shared/workspace-view/workspace-row-filters.ts
//   src/shared/workspace-view/workspace-row-sort.ts
//   src/shared/worktree/visibility/workspace-kinds.ts
//   src/shared/sidebar-list/sorting/stamp-order.ts
//   src/shared/sidebar-list/sections/pinned-group-rows.ts
//   src/shared/sidebar-list/lineage/worktree-lineage-placement.ts
//   src/shared/sidebar-list/lineage/worktree-occurrence-plan.ts (commit 544803b9c3fb)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The groups of the list of workspaces: what is hidden, what goes together and what comes first.

use orcxide_core::statuses::{StatusDefinition, column_of};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use orcxide_core::{Details, Project, Status, Worktree, resolved_parents};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum GroupBy {
    None,
    Status,
    /// By the pull request of the branch.
    Pr,
    #[default]
    Project,
}

impl GroupBy {
    pub(super) const ALL: [Self; 4] = [Self::None, Self::Status, Self::Pr, Self::Project];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Status => "Status",
            Self::Pr => "PR",
            Self::Project => "Project",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum SortBy {
    Name,
    /// Orca's "Agent Activity".
    Activity,
    #[default]
    Recent,
    Project,
    Manual,
}

impl SortBy {
    pub(super) const ALL: [Self; 5] = [
        Self::Name,
        Self::Activity,
        Self::Recent,
        Self::Project,
        Self::Manual,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Activity => "Agent Activity",
            Self::Recent => "Recent",
            Self::Project => "Project",
            Self::Manual => "Manual",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum ProjectOrder {
    /// As they were added, or dragged.
    #[default]
    Manual,
    /// The one with the most recent activity first.
    Recent,
}

impl ProjectOrder {
    pub(super) const ALL: [Self; 2] = [Self::Manual, Self::Recent];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Recent => "Recent",
        }
    }
}

/// One of the switches under "Filters".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Filter {
    HideSleeping,
    /// The primary checkouts stay while the sleeping ones are hidden.
    ExceptDefaultBranch,
    HideDefaultBranch,
    HideCliCreated,
    HideAutomationCreated,
    HideDetachedHead,
    /// Those that another window has; only the main window offers it.
    HidePoppedOut,
}

impl Filter {
    pub(super) const ALL: [Self; 7] = [
        Self::HideSleeping,
        Self::ExceptDefaultBranch,
        Self::HideDefaultBranch,
        Self::HideCliCreated,
        Self::HideAutomationCreated,
        Self::HideDetachedHead,
        Self::HidePoppedOut,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::HideSleeping => "Hide sleeping",
            Self::ExceptDefaultBranch => "Except default branch",
            Self::HideDefaultBranch => "Hide default branch",
            Self::HideCliCreated => "Hide CLI-created",
            Self::HideAutomationCreated => "Hide automation-created",
            Self::HideDetachedHead => "Hide detached HEAD",
            Self::HidePoppedOut => "Hide popped-out workspaces",
        }
    }
}

/// What is left out of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Filters {
    /// The switches that are on.
    pub(super) on: BTreeSet<Filter>,
    /// The repositories that are listed; all when empty.
    pub(super) projects: Vec<PathBuf>,
    /// A workspace that a bot made, or that was handed to one, is listed in its project too. Without it, only under
    /// the bot.
    pub(super) list_bot_workspaces: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            on: BTreeSet::from([Filter::ExceptDefaultBranch]),
            projects: Vec::new(),
            list_bot_workspaces: false,
        }
    }
}

impl Filters {
    pub(super) fn get(&self, filter: Filter) -> bool {
        self.on.contains(&filter)
    }

    pub(super) fn toggle(&mut self, filter: Filter) {
        if !self.on.remove(&filter) {
            self.on.insert(filter);
        }
    }

    /// How many of them narrow the list. The exemption narrows it only while the sleeping ones are hidden.
    pub(super) fn active(&self) -> usize {
        let narrows = |filter| match filter {
            Filter::ExceptDefaultBranch => self.get(Filter::HideSleeping) && !self.get(filter),
            _ => self.get(filter),
        };
        let switches = Filter::ALL.into_iter().filter(|&filter| narrows(filter));
        switches.count() + self.projects.len()
    }
}

/// Where the pull request of a workspace stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PrGroup {
    Done,
    InReview,
    /// A draft, or none yet.
    #[default]
    InProgress,
    Closed,
}

impl PrGroup {
    /// In the order of the lanes.
    pub(super) const ALL: [Self; 4] = [Self::Done, Self::InReview, Self::InProgress, Self::Closed];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Done => "Done",
            Self::InReview => "In review",
            Self::InProgress => "In progress",
            Self::Closed => "Closed",
        }
    }
}

/// How the list is arranged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Arrangement {
    pub(super) group_by: GroupBy,
    pub(super) sort_by: SortBy,
    pub(super) project_order: ProjectOrder,
    pub(super) filters: Filters,
    /// The workspaces and the repositories in the order they were dragged into.
    pub(super) workspaces: Vec<PathBuf>,
    pub(super) projects: Vec<PathBuf>,
    /// The groups that are folded, by [`Head::key`].
    pub(super) folded: Vec<String>,
    /// Whether the pinned ones are in the other groups too, as the settings say.
    #[serde(skip)]
    pub(super) keep_pinned_in_lists: bool,
}

/// What only the window knows of a workspace.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Facts {
    /// No terminal is open in it.
    pub(super) sleeping: bool,
    /// It is the one that is shown, which stays listed.
    pub(super) shown: bool,
    /// When something last happened in it, in seconds since 1970; 0 when never.
    pub(super) activity: u64,
    /// The lower the sooner it wants the user: it asks, it is done and unread, it works, the rest.
    pub(super) attention: u8,
    pub(super) pr: PrGroup,
    pub(super) away: Away,
}

/// Why a workspace may be listed somewhere else only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Away {
    /// Another window has it, and this one nothing of it.
    pub(super) popped_out: bool,
    /// The list of bots has it, under the bot that holds it.
    pub(super) under_bot: bool,
}

/// A worktree of the list: the repository it is of and its place in git's list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) project: usize,
    pub(super) place: usize,
    /// How many workspaces it is nested under in its group.
    pub(super) depth: usize,
    /// How many are nested right under it there.
    pub(super) children: usize,
    /// It is of another repository than the one it is nested under.
    pub(super) foreign: bool,
}

/// What a group is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Head {
    Pinned,
    Project(usize),
    Status(Status),
    Pr(PrGroup),
    /// Everything, without a heading.
    All,
}

impl Head {
    /// The name its folding is kept by.
    pub(super) fn key(self, projects: &[Project]) -> String {
        match self {
            Self::Pinned => "pinned".to_owned(),
            Self::Project(at) => projects
                .get(at)
                .map_or_default(|p| format!("repo:{}", p.repository.path.display())),
            Self::Status(status) => format!("status:{}", status.id()),
            Self::Pr(group) => format!("pr:{}", group.name()),
            Self::All => "all".to_owned(),
        }
    }
}

#[derive(Debug)]
pub(super) struct Group {
    pub(super) head: Head,
    pub(super) entries: Vec<Entry>,
}

/// The name a workspace is shown by.
pub(super) fn name_of(project: &Project, worktree: &Worktree) -> String {
    project
        .details
        .get(&worktree.path)
        .and_then(|details| details.name.clone())
        .or_else(|| worktree.branch.clone())
        .unwrap_or_else(|| {
            worktree
                .path
                .file_name()
                .map_or_default(|n| n.to_string_lossy().into_owned())
        })
}

/// Whether the filters leave this worktree in the list. A folder has no branch to be hidden by.
fn listed(
    project: &Project,
    place: usize,
    worktree: &Worktree,
    filters: &Filters,
    facts: Facts,
) -> bool {
    if !filters.projects.is_empty() && !filters.projects.contains(&project.repository.path) {
        return false;
    }
    if facts.away.under_bot && !filters.list_bot_workspaces {
        return false;
    }
    if project.repository.folder {
        return true;
    }
    let primary = place == 0;
    let details = project.details.get(&worktree.path);
    let detached = worktree.branch.is_none() && !worktree.bare;
    let kind = (filters.get(Filter::HideDefaultBranch) && primary)
        || (filters.get(Filter::HideCliCreated) && details.is_some_and(|d| d.from_cli))
        || (filters.get(Filter::HideAutomationCreated)
            && details.is_some_and(|d| d.from_automation))
        || (filters.get(Filter::HideDetachedHead) && detached);
    let swept = filters.get(Filter::HideSleeping)
        && facts.sleeping
        && !facts.shown
        && !(primary && filters.get(Filter::ExceptDefaultBranch));
    let popped_out = facts.away.popped_out && filters.get(Filter::HidePoppedOut);
    !kind && !swept && !popped_out
}

/// Whether the filters that hide a kind of worktree take the one at `path` out of the list. Which projects are
/// listed is a matter of the view, not of this.
pub(super) fn hidden(projects: &[Project], path: &Path, filters: &Filters, facts: Facts) -> bool {
    let every = Filters {
        on: filters.on.clone(),
        projects: Vec::new(),
        list_bot_workspaces: filters.list_bot_workspaces,
    };
    projects.iter().any(|project| {
        let mut worktrees = project.worktrees.iter().enumerate();
        worktrees.any(|(place, worktree)| {
            worktree.path == path && !listed(project, place, worktree, &every, facts)
        })
    })
}

/// How text is compared: without regard to case, and runs of digits as numbers.
pub(super) fn natural(text: &str) -> Vec<(u64, String)> {
    let mut parts = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let digit = rest.starts_with(|c: char| c.is_ascii_digit());
        let end = rest
            .find(|c: char| c.is_ascii_digit() != digit)
            .unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        parts.push(if digit {
            (run.parse().unwrap_or(u64::MAX), String::new())
        } else {
            (u64::MAX, run.to_lowercase())
        });
        rest = after;
    }
    parts
}

/// Where a path stands in the order it was dragged into: those that never were come after.
fn dragged(order: &[PathBuf], path: &Path) -> usize {
    order.iter().position(|p| p == path).unwrap_or(usize::MAX)
}

/// The key that sorts one workspace among others.
type Key = (
    u8,
    Reverse<u64>,
    usize,
    Vec<(u64, String)>,
    Vec<(u64, String)>,
    usize,
    usize,
);

fn key(
    project: &Project,
    at: Entry,
    worktree: &Worktree,
    arrangement: &Arrangement,
    facts: Facts,
) -> Key {
    let by = arrangement.sort_by;
    let attention = if by == SortBy::Activity {
        facts.attention
    } else {
        0
    };
    let recent = matches!(by, SortBy::Recent | SortBy::Activity).then_some(facts.activity);
    let manual = if by == SortBy::Manual {
        dragged(&arrangement.workspaces, &worktree.path)
    } else {
        0
    };
    let repository = if by == SortBy::Project {
        natural(&project.repository.name)
    } else {
        Vec::new()
    };
    let name = natural(&name_of(project, worktree));
    let recent = Reverse(recent.unwrap_or(0));
    (
        attention, recent, manual, repository, name, at.project, at.place,
    )
}

/// The repositories in the order their headings take.
fn project_order(
    projects: &[Project],
    arrangement: &Arrangement,
    facts: &impl Fn(&Path) -> Facts,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..projects.len()).collect();
    let wanted = &arrangement.filters.projects;
    order.retain(|&at| {
        let repository = &projects[at].repository;
        !repository.settings.hidden && (wanted.is_empty() || wanted.contains(&repository.path))
    });
    match arrangement.project_order {
        ProjectOrder::Manual => {
            order.sort_by_key(|&at| dragged(&arrangement.projects, &projects[at].repository.path));
        }
        ProjectOrder::Recent => order.sort_by_cached_key(|&at| {
            let worktrees = projects[at].worktrees.iter();
            Reverse(worktrees.map(|w| facts(&w.path).activity).max())
        }),
    }
    order
}

/// The groups of the list, in order, each with its workspaces in order. A repository has its group even when it
/// lists nothing, so that a workspace can be made in it; the other groups are there only with something in them.
pub(super) fn arrange(
    projects: &[Project],
    arrangement: &Arrangement,
    board: &[StatusDefinition],
    facts: &impl Fn(&Path) -> Facts,
) -> Vec<Group> {
    let details = |entry: Entry| -> Details {
        let project = &projects[entry.project];
        let path = &project.worktrees[entry.place].path;
        project.details.get(path).cloned().unwrap_or_default()
    };
    let mut entries: Vec<(Key, Entry)> = Vec::new();
    let listed_projects = projects.iter().enumerate();
    for (at, project) in listed_projects.filter(|(_, p)| !p.repository.settings.hidden) {
        for (place, worktree) in project.worktrees.iter().enumerate() {
            let known = facts(&worktree.path);
            if listed(project, place, worktree, &arrangement.filters, known) {
                let entry = Entry {
                    project: at,
                    place,
                    ..Entry::default()
                };
                entries.push((key(project, entry, worktree, arrangement, known), entry));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let entries: Vec<Entry> = entries.into_iter().map(|(_, entry)| entry).collect();
    let nesting = Nesting::of(projects, &entries);
    // What is nested under a pinned one goes with it.
    let is_pinned = |&entry: &Entry| nesting.chain(entry).any(|e| details(e).pinned);
    let pinned: Vec<Entry> = entries.iter().copied().filter(is_pinned).collect();
    let others: Vec<Entry> = entries
        .into_iter()
        .filter(|entry| arrangement.keep_pinned_in_lists || !is_pinned(entry))
        .collect();
    // Where an entry goes is where the one at the top of its nest goes.
    let of = |wanted: &dyn Fn(Entry) -> bool| -> Vec<Entry> {
        let root = |e| nesting.chain(e).last().unwrap_or(e);
        others
            .iter()
            .copied()
            .filter(|&e| wanted(root(e)))
            .collect()
    };
    let filled = |head, entries: Vec<Entry>| {
        (!entries.is_empty()).then(|| Group {
            head,
            entries: nesting.nest(&entries),
        })
    };
    let mut groups: Vec<Group> = filled(Head::Pinned, pinned).into_iter().collect();
    match arrangement.group_by {
        GroupBy::None => groups.extend(filled(Head::All, others.clone())),
        GroupBy::Status => groups.extend(board.iter().filter_map(|defined| {
            let status = defined.id;
            let in_it = |e: Entry| column_of(details(e).status, board) == status;
            filled(Head::Status(status), of(&in_it))
        })),
        GroupBy::Pr => groups.extend(PrGroup::ALL.into_iter().filter_map(|group| {
            let in_it = |e: Entry| {
                let path = &projects[e.project].worktrees[e.place].path;
                facts(path).pr == group
            };
            filled(Head::Pr(group), of(&in_it))
        })),
        GroupBy::Project => groups.extend(
            project_order(projects, arrangement, facts)
                .into_iter()
                .map(|at| {
                    let mut entries = of(&|e| e.project == at);
                    // Under its repository the primary checkout leads, unless the order is the user's own.
                    if arrangement.sort_by != SortBy::Manual {
                        entries.sort_by_key(|e| e.place != 0);
                    }
                    Group {
                        head: Head::Project(at),
                        entries: nesting.nest(&entries),
                    }
                }),
        ),
    }
    groups
}

/// Which of the listed entries is nested under which.
struct Nesting {
    /// By project and place.
    parents: BTreeMap<(usize, usize), Entry>,
}

impl Nesting {
    fn of(projects: &[Project], entries: &[Entry]) -> Self {
        let path = |e: &Entry| projects[e.project].worktrees[e.place].path.clone();
        let listed: BTreeMap<PathBuf, Entry> = entries.iter().map(|e| (path(e), *e)).collect();
        let said = projects
            .iter()
            .flat_map(|project| &project.details)
            .filter_map(|(child, details)| Some((child.clone(), details.parent.clone()?)))
            .collect();
        let parents = resolved_parents(&said, &listed.keys().cloned().collect());
        let parents = parents
            .into_iter()
            .filter_map(|(child, parent)| {
                let child = listed.get(&child)?;
                Some(((child.project, child.place), *listed.get(&parent)?))
            })
            .collect();
        Self { parents }
    }

    /// The entry and those above it, the top one last.
    fn chain(&self, entry: Entry) -> impl Iterator<Item = Entry> {
        std::iter::successors(Some(entry), |e| {
            self.parents.get(&(e.project, e.place)).copied()
        })
    }

    /// The entries of a group with each followed by what is nested under it, in the order they came in.
    fn nest(&self, entries: &[Entry]) -> Vec<Entry> {
        let members: BTreeSet<(usize, usize)> =
            entries.iter().map(|e| (e.project, e.place)).collect();
        let mut children: BTreeMap<(usize, usize), Vec<Entry>> = BTreeMap::new();
        let mut waiting = Vec::new();
        for &entry in entries {
            let parent = self.parents.get(&(entry.project, entry.place));
            match parent.filter(|p| members.contains(&(p.project, p.place))) {
                Some(parent) => children
                    .entry((parent.project, parent.place))
                    .or_default()
                    .push(Entry {
                        foreign: parent.project != entry.project,
                        ..entry
                    }),
                None => waiting.push(entry),
            }
        }
        waiting.reverse();
        let mut nested = Vec::with_capacity(entries.len());
        while let Some(mut entry) = waiting.pop() {
            let under = children.remove(&(entry.project, entry.place));
            let under = under.unwrap_or_default();
            entry.children = under.len();
            waiting.extend(under.into_iter().rev().map(|child| Entry {
                depth: entry.depth + 1,
                ..child
            }));
            nested.push(entry);
        }
        nested
    }
}

/// What the folding of the workspaces nested under `path` is kept by.
pub(super) fn lineage_key(path: &Path) -> String {
    format!("lineage:{}", path.display())
}

/// The entries of a nested list without those that `keep` does not keep; what was nested under one of them moves up
/// to what holds it.
pub(super) fn pruned(entries: &[Entry], keep: impl Fn(Entry) -> bool) -> Vec<Entry> {
    let mut kept: Vec<Entry> = Vec::new();
    // The entries above the one that is looked at: how deep they were, and where they are kept.
    let mut above: Vec<(usize, Option<usize>)> = Vec::new();
    for &entry in entries {
        above.retain(|&(depth, _)| depth < entry.depth);
        let parent = above.iter().rev().find_map(|&(_, at)| at);
        let at = keep(entry).then(|| {
            if let Some(parent) = parent {
                kept[parent].children += 1;
            }
            let depth = parent.map_or(0, |parent| kept[parent].depth + 1);
            kept.push(Entry {
                depth,
                children: 0,
                ..entry
            });
            kept.len() - 1
        });
        above.push((entry.depth, at));
    }
    kept
}

/// The entries of a nested list without what is under one that is `closed`.
pub(super) fn unfolded(entries: &[Entry], closed: impl Fn(Entry) -> bool) -> Vec<Entry> {
    let mut below = usize::MAX;
    let mut shown = Vec::new();
    for &entry in entries {
        if entry.depth > below {
            continue;
        }
        below = if closed(entry) {
            entry.depth
        } else {
            usize::MAX
        };
        shown.push(entry);
    }
    shown
}

/// `order` with `moved` put before `target`, or after it when it came from before; `shown` are the ones that are
/// listed, in their order, which become part of it.
pub(super) fn moved(
    order: &[PathBuf],
    shown: &[PathBuf],
    moved: &Path,
    target: &Path,
) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = shown.to_vec();
    all.extend(order.iter().filter(|p| !shown.contains(p)).cloned());
    let (Some(from), Some(to)) = (
        all.iter().position(|p| p == moved),
        all.iter().position(|p| p == target),
    ) else {
        return order.to_vec();
    };
    let path = all.remove(from);
    all.insert(to, path);
    all
}

/// The order after all of `dragged`, which are of `shown` and in its order, were dropped on `target`: they stand
/// together where one of them alone would.
pub(super) fn moved_together(
    order: &[PathBuf],
    shown: &[PathBuf],
    dragged: &[PathBuf],
    target: &Path,
) -> Vec<PathBuf> {
    let at = |wanted: &Path| shown.iter().position(|p| p == wanted);
    let (Some(first), Some(to)) = (dragged.first().and_then(|p| at(p)), at(target)) else {
        return order.to_vec();
    };
    if dragged.iter().any(|p| p == target) {
        return order.to_vec();
    }
    let mut all: Vec<PathBuf> = shown.to_vec();
    all.extend(order.iter().filter(|p| !shown.contains(p)).cloned());
    all.retain(|p| !dragged.contains(p));
    let Some(mut into) = all.iter().position(|p| p == target) else {
        return order.to_vec();
    };
    // Dragged down they come after the target, and dragged up before it.
    if first < to {
        into += 1;
    }
    all.splice(into..into, dragged.iter().cloned());
    all
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orcxide_core::{Repository, RepositorySettings};

    use super::*;

    #[test]
    fn several_dragged_rows_stand_together_at_the_target() {
        let paths = |names: &str| -> Vec<PathBuf> { names.split(' ').map(PathBuf::from).collect() };
        let shown = paths("a b c d e");
        let dropped = |dragged: &str, target: &str| {
            moved_together(&[], &shown, &paths(dragged), Path::new(target))
        };
        assert_eq!(dropped("a c", "d"), paths("b d a c e"));
        assert_eq!(dropped("c e", "b"), paths("a c e b d"));
        assert_eq!(dropped("a c", "c"), Vec::<PathBuf>::new());
    }

    fn project(name: &str, branches: &[&str], details: &[(&str, Details)]) -> Project {
        let path = |branch: &str| PathBuf::from(format!("/{name}/{branch}"));
        Project {
            repository: Repository {
                path: format!("/{name}").into(),
                name: name.to_owned(),
                folder: false,
                settings: RepositorySettings::default(),
            },
            worktrees: branches
                .iter()
                .map(|&branch| Worktree {
                    path: path(branch),
                    branch: (branch != "loose").then(|| branch.to_owned()),
                    bare: false,
                    locked: false,
                    missing: false,
                })
                .collect(),
            details: details
                .iter()
                .map(|(branch, details)| (path(branch), details.clone()))
                .collect::<BTreeMap<_, _>>(),
            problem: None,
            task_folders: std::collections::BTreeMap::default(),
        }
    }

    fn projects() -> Vec<Project> {
        let pinned = Details {
            pinned: true,
            ..Details::default()
        };
        let done = Details {
            status: Status::DONE,
            from_cli: true,
            ..Details::default()
        };
        vec![
            project("web", &["main", "fix-10", "fix-9"], &[("fix-9", done)]),
            project("api", &["main", "loose", "Zed"], &[("Zed", pinned)]),
        ]
    }

    /// `web/fix-9` wants the user, `api/loose` is where something happened last.
    fn known(path: &Path) -> Facts {
        let path = path.to_string_lossy();
        Facts {
            sleeping: path != "/web/fix-10",
            shown: false,
            away: Away::default(),
            activity: match &*path {
                "/api/loose" => 30,
                "/web/fix-10" => 20,
                _ => 0,
            },
            attention: if path == "/web/fix-9" { 0 } else { 3 },
            pr: if path == "/web/fix-9" {
                PrGroup::Done
            } else {
                PrGroup::InProgress
            },
        }
    }

    /// Each group as its head and the names of its workspaces.
    fn shown(arrangement: &Arrangement) -> Vec<String> {
        let projects = projects();
        arrange(
            &projects,
            arrangement,
            &orcxide_core::statuses::defaults(),
            &known,
        )
        .iter()
        .map(|group| {
            let names: Vec<String> = group
                .entries
                .iter()
                .map(|e| {
                    let project = &projects[e.project];
                    let path = &project.worktrees[e.place].path;
                    path.to_string_lossy().trim_start_matches('/').to_owned()
                })
                .collect();
            format!("{}: {}", group.head.key(&projects), names.join(" "))
        })
        .collect()
    }

    #[test]
    fn a_hidden_project_and_its_workspaces_are_not_listed() {
        let mut projects = projects();
        projects[1].repository.settings.hidden = true;
        for group_by in [GroupBy::None, GroupBy::Status, GroupBy::Project] {
            let arrangement = Arrangement {
                group_by,
                ..Arrangement::default()
            };
            let groups = arrange(
                &projects,
                &arrangement,
                &orcxide_core::statuses::defaults(),
                &known,
            );
            let entries = groups.iter().flat_map(|group| &group.entries);
            assert!(entries.clone().all(|entry| entry.project == 0));
            assert_eq!(entries.count(), 3, "{group_by:?}");
            assert!(groups.iter().all(|group| group.head != Head::Project(1)));
        }
    }

    fn with(edit: impl FnOnce(&mut Arrangement)) -> Vec<String> {
        let mut arrangement = Arrangement {
            group_by: GroupBy::None,
            ..Arrangement::default()
        };
        edit(&mut arrangement);
        shown(&arrangement)
    }

    #[test]
    fn the_usual_is_by_repository_and_recent_with_the_pinned_and_primary_first() {
        assert_eq!(
            shown(&Arrangement::default()),
            [
                "pinned: api/Zed",
                "repo:/web: web/main web/fix-10 web/fix-9",
                "repo:/api: api/main api/loose",
            ]
        );
    }

    #[test]
    fn a_pinned_one_stays_in_its_list_when_that_is_asked_for() {
        let rows = with(|a| a.keep_pinned_in_lists = true);
        assert_eq!(rows[0], "pinned: api/Zed");
        assert!(rows[1..].iter().any(|row| row.contains("api/Zed")));
        let rows = with(|a| a.keep_pinned_in_lists = false);
        assert!(!rows[1..].iter().any(|row| row.contains("api/Zed")));
    }

    #[test]
    fn workspaces_are_sorted_as_chosen() {
        let sorted = |sort_by| with(|a| a.sort_by = sort_by)[1].clone();
        assert_eq!(
            sorted(SortBy::Name),
            "all: web/fix-9 web/fix-10 api/loose web/main api/main"
        );
        assert_eq!(
            sorted(SortBy::Activity),
            "all: web/fix-9 api/loose web/fix-10 web/main api/main"
        );
        assert_eq!(
            sorted(SortBy::Project),
            "all: api/loose api/main web/fix-9 web/fix-10 web/main"
        );
        let by_hand = with(|a| {
            a.sort_by = SortBy::Manual;
            a.workspaces = vec!["/web/main".into(), "/api/loose".into()];
        });
        assert_eq!(
            by_hand[1],
            "all: web/main api/loose web/fix-9 web/fix-10 api/main"
        );
    }

    #[test]
    fn statuses_make_groups_in_the_order_of_the_work() {
        assert_eq!(
            with(|a| a.group_by = GroupBy::Status),
            [
                "pinned: api/Zed",
                "status:in-progress: api/loose web/fix-10 web/main api/main",
                "status:completed: web/fix-9",
            ]
        );
    }

    #[test]
    fn pull_requests_make_lanes() {
        assert_eq!(
            with(|a| a.group_by = GroupBy::Pr),
            [
                "pinned: api/Zed",
                "pr:Done: web/fix-9",
                "pr:In progress: api/loose web/fix-10 web/main api/main",
            ]
        );
    }

    #[test]
    fn repositories_go_by_their_order_or_their_last_activity() {
        let heads = |edit: fn(&mut Arrangement)| {
            let mut arrangement = Arrangement::default();
            edit(&mut arrangement);
            shown(&arrangement).split_off(1)
        };
        assert!(heads(|a| a.project_order = ProjectOrder::Recent)[0].starts_with("repo:/api"));
        assert!(heads(|a| a.projects = vec!["/api".into()])[0].starts_with("repo:/api"));
    }

    #[test]
    fn what_a_filter_hides_is_not_listed() {
        let hidden = |filters: &[Filter]| {
            with(|a| filters.iter().for_each(|&f| a.filters.toggle(f)))
                .pop()
                .expect("a group")
        };
        assert_eq!(
            hidden(&[Filter::HideSleeping]),
            "all: web/fix-10 web/main api/main"
        );
        assert_eq!(
            hidden(&[Filter::HideSleeping, Filter::ExceptDefaultBranch]),
            "all: web/fix-10"
        );
        assert_eq!(
            hidden(&[Filter::HideDefaultBranch]),
            "all: api/loose web/fix-10 web/fix-9"
        );
        assert_eq!(
            hidden(&[Filter::HideCliCreated, Filter::HideDetachedHead]),
            "all: web/fix-10 web/main api/main"
        );
        let one = with(|a| a.filters.projects = vec!["/web".into()]);
        assert_eq!(one, ["all: web/fix-10 web/fix-9 web/main"]);
        // What a bot holds is listed under the bot only, unless that is turned off.
        let held = |listed: bool| {
            let arrangement = Arrangement {
                filters: Filters {
                    list_bot_workspaces: listed,
                    ..Filters::default()
                },
                ..Arrangement::default()
            };
            let facts = |path: &Path| Facts {
                away: Away {
                    popped_out: false,
                    under_bot: path == Path::new("/web/fix-9"),
                },
                ..known(path)
            };
            let groups = arrange(
                &projects(),
                &arrangement,
                &orcxide_core::statuses::defaults(),
                &facts,
            );
            groups
                .iter()
                .map(|group| group.entries.len())
                .sum::<usize>()
        };
        assert_eq!(held(false) + 1, held(true));
        let mut filters = Filters::default();
        assert_eq!(filters.active(), 0);
        filters.toggle(Filter::ExceptDefaultBranch);
        assert_eq!(filters.active(), 0);
        filters.toggle(Filter::HideSleeping);
        assert_eq!(filters.active(), 2);
    }

    /// Each row of each group as its indentation, its path and the marks of nesting.
    fn nested(projects: &[Project], group_by: GroupBy) -> Vec<String> {
        let arrangement = Arrangement {
            group_by,
            ..Arrangement::default()
        };
        arrange(
            projects,
            &arrangement,
            &orcxide_core::statuses::defaults(),
            &known,
        )
        .iter()
        .map(|group| {
            let rows: Vec<String> = group.entries.iter().map(|&e| row(projects, e)).collect();
            format!("{}: {}", group.head.key(projects), rows.join(" "))
        })
        .collect()
    }

    fn row(projects: &[Project], e: Entry) -> String {
        let path = &projects[e.project].worktrees[e.place].path;
        let path = path.to_string_lossy();
        let foreign = if e.foreign { "*" } else { "" };
        format!("{}{}{foreign}", ">".repeat(e.depth), &path[1..])
    }

    fn under(projects: &mut [Project], project: usize, child: &str, parent: &str) {
        let details = projects[project].details.entry(child.into()).or_default();
        details.parent = Some(parent.into());
    }

    #[test]
    fn a_child_is_listed_under_its_parent_even_in_another_repository() {
        let mut projects = projects();
        under(&mut projects, 1, "/api/loose", "/web/fix-10");
        under(&mut projects, 0, "/web/fix-9", "/api/loose");
        assert_eq!(
            nested(&projects, GroupBy::Project),
            [
                "pinned: api/Zed",
                "repo:/web: web/main web/fix-10 >api/loose* >>web/fix-9*",
                "repo:/api: api/main",
            ]
        );
        // The group is that of the one at the top, whatever the status of those below.
        assert_eq!(
            nested(&projects, GroupBy::Status),
            [
                "pinned: api/Zed",
                "status:in-progress: web/fix-10 >api/loose* >>web/fix-9* web/main api/main",
            ]
        );
    }

    #[test]
    fn what_is_under_a_pinned_one_is_pinned_with_it_and_a_hidden_parent_nests_nothing() {
        let mut projects = projects();
        under(&mut projects, 0, "/web/fix-10", "/api/Zed");
        assert_eq!(
            nested(&projects, GroupBy::Project),
            [
                "pinned: api/Zed >web/fix-10*",
                "repo:/web: web/main web/fix-9",
                "repo:/api: api/main api/loose",
            ]
        );
        projects[1].repository.settings.hidden = true;
        assert_eq!(
            nested(&projects, GroupBy::None),
            ["all: web/fix-10 web/fix-9 web/main"]
        );
    }

    #[test]
    fn folding_and_leaving_out_keep_the_rest_in_place() {
        let mut projects = projects();
        under(&mut projects, 0, "/web/fix-10", "/web/main");
        under(&mut projects, 0, "/web/fix-9", "/web/fix-10");
        let groups = arrange(
            &projects,
            &Arrangement::default(),
            &orcxide_core::statuses::defaults(),
            &known,
        );
        let web = &groups[1].entries;
        let shown = |entries: Vec<Entry>| -> Vec<String> {
            entries.into_iter().map(|e| row(&projects, e)).collect()
        };
        assert_eq!(
            shown(unfolded(web, |e| e.place == 1)),
            ["web/main", ">web/fix-10"]
        );
        let without = pruned(web, |e| e.place != 1);
        assert_eq!(without[0].children, 1);
        assert_eq!(shown(without), ["web/main", ">web/fix-9"]);
    }

    #[test]
    fn what_is_dragged_takes_the_place_it_is_dropped_on() {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let shown = paths(&["a", "b", "c"]);
        let order = paths(&["c", "gone"]);
        let drag = |from: &str, to: &str| moved(&order, &shown, Path::new(from), Path::new(to));
        assert_eq!(drag("a", "c"), paths(&["b", "c", "a", "gone"]));
        assert_eq!(drag("c", "a"), paths(&["c", "a", "b", "gone"]));
        assert_eq!(drag("x", "a"), order);
    }
}
