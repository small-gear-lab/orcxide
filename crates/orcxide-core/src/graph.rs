// The commits of the Git Graph, the lanes it draws and what is done with a commit follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3:
//   src/shared/git/history/git-history-graph.ts
//   src/shared/git/history/git-history-execution.ts
//   src/main/git/worktrees/checkout/commit-actions.ts
//   src/main/git/worktrees/checkout/create-branch.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The graph of the commits of a repository, and what can be done with one of them.

use std::path::Path;

use crate::conflict::{Operation, paused};
use crate::git::{self, Error};
use crate::history::CommitId;

/// The commits that are listed at first, and that "Load more" adds.
pub const GRAPH_PAGE: usize = 50;
/// How many colors the lanes take by turns, after those of the current branch and of its upstream.
pub const LANE_COLORS: usize = 5;
/// The color of the lane of the current branch, and of that of its upstream; the others start after them.
pub const CURRENT_COLOR: usize = 0;
pub const UPSTREAM_COLOR: usize = 1;
const FIRST_LANE_COLOR: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Branch,
    Remote,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub kind: RefKind,
    /// Without `refs/heads/`, `refs/remotes/` or `refs/tags/`.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub id: CommitId,
    pub parents: Vec<CommitId>,
    pub refs: Vec<Ref>,
    pub short: String,
    pub author: String,
    pub email: String,
    /// Seconds since 1970.
    pub when: u64,
    pub subject: String,
    /// The message after the subject.
    pub body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Graph {
    /// Children before their parents.
    pub commits: Vec<Node>,
    pub has_more: bool,
    pub head: Option<CommitId>,
    /// The branch that is checked out.
    pub branch: Option<String>,
    /// Its upstream, as `origin/main`.
    pub upstream: Option<String>,
    /// Of the chosen branches and tags, those that are still there, when not all of them are.
    pub left: Option<Vec<String>>,
}

fn refs(decoration: &str) -> Vec<Ref> {
    decoration
        .split(", ")
        .filter_map(|one| {
            let one = one.strip_prefix("HEAD -> ").unwrap_or(one);
            let kinds = [
                (RefKind::Tag, "tag: refs/tags/"),
                (RefKind::Branch, "refs/heads/"),
                (RefKind::Remote, "refs/remotes/"),
            ];
            let (kind, name) = kinds
                .into_iter()
                .find_map(|(kind, prefix)| Some((kind, one.strip_prefix(prefix)?)))?;
            // The default branch of a remote is a second name for one of its branches.
            if kind == RefKind::Remote && name.ends_with("/HEAD") {
                return None;
            }
            Some(Ref {
                kind,
                name: name.to_owned(),
            })
        })
        .collect()
}

fn parsed(log: &str) -> Vec<Node> {
    log.split('\0')
        .filter_map(|record| {
            let mut fields = record.splitn(9, '\u{1f}');
            Some(Node {
                id: CommitId::new(fields.next()?)?,
                short: fields.next()?.to_owned(),
                parents: fields
                    .next()?
                    .split(' ')
                    .filter_map(CommitId::new)
                    .collect(),
                author: fields.next()?.to_owned(),
                email: fields.next()?.to_owned(),
                when: fields.next()?.parse().unwrap_or_default(),
                refs: refs(fields.next()?),
                subject: fields.next()?.to_owned(),
                body: fields.next()?.trim_end().to_owned(),
            })
        })
        .collect()
}

/// Whose history the graph shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GraphFilter {
    /// Every branch and tag.
    #[default]
    All,
    /// What is checked out.
    Head,
    /// These branches and tags, by their full names.
    Chosen(Vec<String>),
}

/// A branch or a tag that can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRef {
    /// As `refs/heads/main`.
    pub id: String,
    pub name: String,
    pub kind: RefKind,
}

/// The most that a search lists.
const REFS: usize = 100;

/// The branches and tags that have `query` in their names, the latest first.
///
/// # Errors
///
/// When `git` fails.
pub fn graph_refs(directory: &Path, query: &str) -> Result<Vec<GraphRef>, Error> {
    let listed = git::run(
        directory,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let query = query.trim().to_lowercase();
    Ok(listed
        .lines()
        .filter_map(|id| {
            let kinds = [
                (RefKind::Branch, "refs/heads/"),
                (RefKind::Remote, "refs/remotes/"),
                (RefKind::Tag, "refs/tags/"),
            ];
            let (kind, name) = kinds
                .into_iter()
                .find_map(|(kind, prefix)| Some((kind, id.strip_prefix(prefix)?)))?;
            // The default branch of a remote is a second name for one of its branches.
            let second = kind == RefKind::Remote && name.ends_with("/HEAD");
            (!second && name.to_lowercase().contains(&query)).then(|| GraphRef {
                id: id.to_owned(),
                name: name.to_owned(),
                kind,
            })
        })
        .take(REFS)
        .collect())
}

/// The newest `limit` commits of what `filter` names. Chosen names that are gone are left out, and with none left it
/// is what is checked out.
///
/// # Errors
///
/// When `git` fails.
pub fn graph(directory: &Path, filter: &GraphFilter, limit: usize) -> Result<Graph, Error> {
    let all = *filter == GraphFilter::All;
    let said = |arguments: &[&str]| {
        git::run(directory, arguments)
            .ok()
            .map(|found| found.trim().to_owned())
            .filter(|found| !found.is_empty())
    };
    let head = said(&["rev-parse", "--verify", "--quiet", "HEAD"]);
    if head.is_none() {
        // Before the first commit there is nothing to list; outside of a repository this says so.
        git::run(directory, &["rev-parse", "--git-dir"])?;
        if !all {
            return Ok(Graph::default());
        }
    }
    let branch = said(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let upstream = said(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
    let count = format!("-n{}", limit.saturating_add(1));
    let mut arguments = vec![
        "log",
        "--no-show-signature",
        "--no-color",
        "--encoding=UTF-8",
        "-z",
        "--topo-order",
        "--decorate=full",
        "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1f%b",
        &count,
    ];
    if all {
        arguments.extend(["--branches", "--remotes", "--tags"]);
    }
    let there = |name: &&String| {
        name.starts_with("refs/")
            && git::run(directory, &["rev-parse", "--verify", "--quiet", name]).is_ok()
    };
    let chosen: Vec<&str> = match filter {
        GraphFilter::Chosen(names) => names.iter().filter(there).map(String::as_str).collect(),
        _ => Vec::new(),
    };
    let checked_out = chosen.is_empty();
    let left = match filter {
        GraphFilter::Chosen(names) if names.len() != chosen.len() => {
            Some(chosen.iter().map(|&name| name.to_owned()).collect())
        }
        _ => None,
    };
    arguments.extend(chosen);
    if head.is_some() && checked_out {
        arguments.push("HEAD");
    }
    arguments.push("--");
    let mut commits = parsed(&git::run_lossy(directory, &arguments)?);
    let has_more = commits.len() > limit;
    commits.truncate(limit);
    Ok(Graph {
        commits,
        has_more,
        head: head.as_deref().and_then(CommitId::new),
        branch,
        upstream,
        left,
    })
}

/// A line of the graph that goes down to a commit that is still to come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lane {
    pub to: CommitId,
    pub color: usize,
}

/// What one row of the graph draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The lanes that come in from above, and those that leave below.
    pub above: Vec<Lane>,
    pub below: Vec<Lane>,
    /// The place and the color of the circle of the commit.
    pub lane: usize,
    pub color: usize,
    /// It is the commit that is checked out.
    pub head: bool,
}

/// The color that the names of a commit give its lane.
fn named_color(graph: &Graph, node: &Node) -> Option<usize> {
    let is = |kind: RefKind, name: &Option<String>| {
        node.refs
            .iter()
            .any(|one| one.kind == kind && Some(&one.name) == name.as_ref())
    };
    if is(RefKind::Branch, &graph.branch) {
        Some(CURRENT_COLOR)
    } else if is(RefKind::Remote, &graph.upstream) {
        Some(UPSTREAM_COLOR)
    } else {
        None
    }
}

/// The lanes of every commit, from the top.
#[must_use]
pub fn lanes(graph: &Graph) -> Vec<Row> {
    let mut frontier: Vec<Lane> = Vec::new();
    let mut turn = LANE_COLORS - 1;
    graph
        .commits
        .iter()
        .map(|node| {
            let above = frontier.clone();
            let mut below = Vec::new();
            let named = named_color(graph, node);
            let mut first = false;
            for lane in &above {
                if lane.to != node.id {
                    below.push(*lane);
                } else if !first && let Some(&parent) = node.parents.first() {
                    below.push(Lane {
                        to: parent,
                        color: named.unwrap_or(lane.color),
                    });
                    first = true;
                }
            }
            for (index, &parent) in node.parents.iter().enumerate().skip(usize::from(first)) {
                let color = if index == 0 {
                    named
                } else {
                    let of = graph.commits.iter().find(|other| other.id == parent);
                    of.and_then(|other| named_color(graph, other))
                };
                let color = color.unwrap_or_else(|| {
                    turn = (turn + 1) % LANE_COLORS;
                    FIRST_LANE_COLOR + turn
                });
                below.push(Lane { to: parent, color });
            }
            let coming = above.iter().position(|lane| lane.to == node.id);
            let lane = coming.unwrap_or(above.len());
            // A root ends its own lane, so its slot below may be another history's.
            let color = match coming {
                Some(at) if node.parents.is_empty() => above[at].color,
                _ => below
                    .get(lane)
                    .or_else(|| above.get(lane))
                    .map_or(CURRENT_COLOR, |found| found.color),
            };
            frontier.clone_from(&below);
            Row {
                above,
                below,
                lane,
                color,
                head: graph.head == Some(node.id),
            }
        })
        .collect()
}

/// What is done with a commit of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitAction {
    /// Check out the branch of this name that stands at the commit.
    CheckoutBranch {
        name: String,
        remote: bool,
    },
    /// Create a branch of this name at the commit, without switching to it.
    CreateBranch(String),
    /// Check the commit out, with no branch.
    Checkout,
    CherryPick,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Where the checkout stands now; `branch` is empty when it is on none.
    Landed {
        commit: CommitId,
        branch: String,
    },
    Created {
        commit: CommitId,
        branch: String,
    },
    /// It stopped for conflicts, which are to be solved.
    Conflicted,
    /// There was nothing to apply or undo.
    Empty,
    /// Nothing was done; why.
    Refused(Refusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Something else is stopped in the middle.
    InProgress(Operation),
    MergeCommit,
    /// Uncommitted changes are in the way.
    Dirty,
    InvalidName,
    Exists(String),
    /// What `git` said.
    Said(String),
}

/// What `git` answered to a command that changes the checkout, in English whatever the language of the user.
fn told(directory: &Path, arguments: &[&str]) -> Result<Result<(), String>, Error> {
    let output = git::command(directory)
        .env("LC_ALL", "C")
        .env("GIT_EDITOR", "true")
        .args(arguments)
        .output()?;
    Ok(if output.status.success() {
        Ok(())
    } else {
        let said = [output.stderr, output.stdout].concat();
        Err(String::from_utf8_lossy(&said).trim().to_owned())
    })
}

fn refusal(said: String) -> Refusal {
    let dirty = [
        "would be overwritten",
        "commit your changes or stash",
        "Please commit or stash",
    ];
    if dirty.iter().any(|phrase| said.contains(phrase)) {
        Refusal::Dirty
    } else {
        Refusal::Said(said)
    }
}

fn stands(directory: &Path) -> Result<Outcome, Error> {
    let head = git::run(directory, &["rev-parse", "--verify", "HEAD"])?;
    let commit = CommitId::new(head.trim())
        .ok_or_else(|| Error::Invalid(crate::words::said("HEAD names no commit", &[])))?;
    let branch = git::run(directory, &["branch", "--show-current"])?;
    Ok(Outcome::Landed {
        commit,
        branch: branch.trim().to_owned(),
    })
}

fn apply(directory: &Path, command: &str, id: CommitId) -> Result<Outcome, Error> {
    let parents = git::run(
        directory,
        &[
            "show",
            "--no-show-signature",
            "--no-patch",
            "--format=%P",
            id.as_str(),
            "--",
        ],
    )?;
    if parents.split_whitespace().count() > 1 {
        return Ok(Outcome::Refused(Refusal::MergeCommit));
    }
    let before = stands(directory)?;
    let Err(said) = told(directory, &[command, "--no-edit", id.as_str()])? else {
        return stands(directory);
    };
    let after = stands(directory)?;
    if after != before {
        return Ok(after);
    }
    let stopped = paused(directory)?.is_some();
    let unmerged = !git::run(directory, &["ls-files", "-u", "--", ":/"])?.is_empty();
    if stopped && unmerged {
        return Ok(Outcome::Conflicted);
    }
    let nothing = said.contains("nothing to commit")
        || said.contains("is now empty")
        || said.contains("nothing added to commit");
    if nothing && !unmerged {
        if stopped {
            // Nothing was staged, so nothing of the user's goes with the step that is left out.
            let _ = told(directory, &[command, "--skip"])?;
        }
        return Ok(Outcome::Empty);
    }
    Ok(Outcome::Refused(refusal(said)))
}

/// Do `action` with the commit `id`. Nothing that is not committed is thrown away: `git` refuses instead.
///
/// # Errors
///
/// When `git` cannot be run.
pub fn commit_action(
    directory: &Path,
    action: &CommitAction,
    id: CommitId,
) -> Result<Outcome, Error> {
    if let CommitAction::CreateBranch(name) = action {
        if told(directory, &["check-ref-format", "--branch", name])?.is_err()
            || name.starts_with('-')
        {
            return Ok(Outcome::Refused(Refusal::InvalidName));
        }
        let start = format!("{}^{{commit}}", id.as_str());
        let made = told(directory, &["branch", "--no-track", "--", name, &start])?;
        return Ok(match made {
            Ok(()) => Outcome::Created {
                commit: id,
                branch: name.clone(),
            },
            Err(said) if said.contains("already exists") => {
                Outcome::Refused(Refusal::Exists(name.clone()))
            }
            Err(said) => Outcome::Refused(Refusal::Said(said)),
        });
    }
    if let Some(found) = paused(directory)? {
        return Ok(Outcome::Refused(Refusal::InProgress(found.operation)));
    }
    let switched = |arguments: &[&str]| -> Result<Outcome, Error> {
        match told(directory, arguments)? {
            Ok(()) => stands(directory),
            Err(said) => Ok(Outcome::Refused(refusal(said))),
        }
    };
    match action {
        CommitAction::CheckoutBranch { name, remote } => {
            if name.starts_with('-') {
                return Ok(Outcome::Refused(Refusal::InvalidName));
            }
            // A branch of a remote is taken as the local one of its name, which follows it when it is new.
            let local = name
                .split_once('/')
                .map(|(_, rest)| rest)
                .filter(|_| *remote);
            let Some(local) = local else {
                return switched(&["switch", name]);
            };
            let full = format!("refs/heads/{local}");
            let known = ["rev-parse", "--verify", "--quiet", &full];
            if git::run(directory, &known).is_ok() {
                switched(&["switch", local])
            } else {
                switched(&["switch", "--track", name])
            }
        }
        CommitAction::Checkout => switched(&["switch", "--detach", id.as_str()]),
        CommitAction::CherryPick => apply(directory, "cherry-pick", id),
        CommitAction::Revert => apply(directory, "revert", id),
        CommitAction::CreateBranch(_) => Ok(Outcome::Refused(Refusal::InvalidName)),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    struct Repository(PathBuf);

    impl Repository {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).expect("directory");
            let repository = Self(root);
            repository.git(&["init", "-q", "-b", "main"]);
            for [name, value] in [
                ["user.name", "t"],
                ["user.email", "t@example.com"],
                ["core.hooksPath", "none"],
                ["commit.gpgsign", "false"],
            ] {
                repository.git(&["config", name, value]);
            }
            repository
        }

        fn git(&self, arguments: &[&str]) -> String {
            git::run(&self.0, arguments).expect("git")
        }

        fn commit(&self, name: &str, content: &str) -> CommitId {
            fs::write(self.0.join(name), content).expect("write");
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", &format!("{name} {content}")]);
            CommitId::new(self.git(&["rev-parse", "HEAD"]).trim()).expect("a name")
        }

        fn act(&self, action: &CommitAction, id: CommitId) -> Outcome {
            commit_action(&self.0, action, id).expect("run")
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_branch_gets_a_lane_of_its_own_until_it_is_merged() {
        let repository = Repository::new("graph");
        assert_eq!(
            graph(&repository.0, &GraphFilter::Head, 10).expect("graph"),
            Graph::default()
        );
        let first = repository.commit("a", "1");
        repository.git(&["switch", "-qc", "side"]);
        repository.commit("b", "1");
        repository.git(&["switch", "-q", "main"]);
        repository.commit("a", "2");
        repository.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
        repository.git(&["tag", "v1", first.as_str()]);
        let found = graph(&repository.0, &GraphFilter::Head, 10).expect("graph");
        assert_eq!(found.commits.len(), 4);
        assert_eq!(found.branch.as_deref(), Some("main"));
        let rows = lanes(&found);
        // The merge opens a second lane, and both come back to the first commit.
        assert!(rows[0].head);
        assert_eq!((rows[0].lane, rows[0].below.len()), (0, 2));
        assert_eq!(rows[0].color, CURRENT_COLOR);
        assert_ne!(rows[0].below[1].color, CURRENT_COLOR);
        assert_eq!(rows[3].above.len(), 2);
        assert_eq!((rows[3].lane, rows[3].below.len()), (0, 0));
        let last = found.commits.last().expect("the first");
        assert_eq!(last.id, first);
        assert_eq!(
            last.refs,
            [Ref {
                kind: RefKind::Tag,
                name: "v1".to_owned()
            }]
        );
        let two = graph(&repository.0, &GraphFilter::Head, 2).expect("graph");
        assert_eq!((two.commits.len(), two.has_more), (2, true));
    }

    #[test]
    fn commits_are_applied_undone_and_checked_out_without_losing_changes() {
        let repository = Repository::new("graph-actions");
        let first = repository.commit("a", "1\n");
        let second = repository.commit("a", "2\n");
        assert_eq!(
            repository.act(&CommitAction::CreateBranch("here".to_owned()), first),
            Outcome::Created {
                commit: first,
                branch: "here".to_owned()
            }
        );
        assert_eq!(
            repository.act(&CommitAction::CreateBranch("here".to_owned()), second),
            Outcome::Refused(Refusal::Exists("here".to_owned()))
        );
        assert_eq!(
            repository.act(&CommitAction::CreateBranch("-D".to_owned()), second),
            Outcome::Refused(Refusal::InvalidName)
        );
        // What is not committed is in the way, and stays.
        fs::write(repository.0.join("a"), "mine\n").expect("write");
        assert_eq!(
            repository.act(&CommitAction::Checkout, first),
            Outcome::Refused(Refusal::Dirty)
        );
        assert_eq!(
            repository.act(&CommitAction::Revert, second),
            Outcome::Refused(Refusal::Dirty)
        );
        assert_eq!(
            fs::read_to_string(repository.0.join("a")).expect("read"),
            "mine\n"
        );
        repository.git(&["checkout", "-q", "--", "a"]);
        let Outcome::Landed { branch, .. } = repository.act(&CommitAction::Revert, second) else {
            panic!("not reverted");
        };
        assert_eq!(branch, "main");
        // Reverted already.
        assert_eq!(
            repository.act(&CommitAction::Revert, second),
            Outcome::Empty
        );
        assert_eq!(
            repository.act(&CommitAction::Checkout, first),
            Outcome::Landed {
                commit: first,
                branch: String::new()
            }
        );
        let here = CommitAction::CheckoutBranch {
            name: "here".to_owned(),
            remote: false,
        };
        assert_eq!(
            repository.act(&here, first),
            Outcome::Landed {
                commit: first,
                branch: "here".to_owned()
            }
        );
        repository.commit("a", "other\n");
        assert_eq!(
            repository.act(&CommitAction::CherryPick, second),
            Outcome::Conflicted
        );
        assert_eq!(
            repository.act(&CommitAction::Checkout, first),
            Outcome::Refused(Refusal::InProgress(Operation::CherryPick))
        );
    }
}
