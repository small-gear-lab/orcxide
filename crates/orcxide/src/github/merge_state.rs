// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/shared/github/pull-requests/merge/pull-request-merge-state.ts
//   src/shared/github/pull-requests/merge/pull-request-auto-merge-availability.ts
//   src/shared/github/pull-requests/merge/pull-request-merge-methods.ts
//   src/renderer/src/components/github/github-pr-merge-state.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether a pull request of GitHub can be merged, and what that is called.

use super::branch::State;

/// What GitHub says of whether a pull request can be merged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN`; empty when that was not told.
    pub mergeable: String,
    /// `CLEAN`, `BEHIND`, `BLOCKED` and so on; empty when that was not told.
    pub status: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED` or empty.
    pub review_decision: String,
    pub auto_merge: bool,
    /// Nothing where the repository did not say.
    pub auto_merge_allowed: Option<bool>,
    pub merge_queue: bool,
    pub viewer_can_merge: Option<bool>,
}

impl Standing {
    pub fn conflicting(&self) -> bool {
        self.mergeable == "CONFLICTING"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Merged,
    Closed,
    Draft,
    ReviewRequired,
    ChangesRequested,
    Conflicts,
    MergeQueue,
    MergeQueueAutoMergeOn,
    StatusUnavailable,
    Behind,
    Blocked,
    MergeableChecksFailed,
    /// Failed checks that were only cancelled.
    ChecksCancelled,
    MergeableChecksPending,
    MergeableChecksPassed,
    Mergeable,
    ChecksPassed,
    Checking,
}

impl Kind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Merged => "Merged",
            Self::Closed => "Closed",
            Self::Draft => "Draft",
            Self::ReviewRequired => "Approval required",
            Self::ChangesRequested => "Changes requested",
            Self::Conflicts => "Conflicts",
            Self::MergeQueue => "Merge when ready",
            Self::MergeQueueAutoMergeOn => "Auto-merge on",
            Self::StatusUnavailable => "Merge",
            Self::Behind => "Behind",
            Self::Blocked => "Blocked",
            Self::MergeableChecksFailed => "Checks failed",
            Self::ChecksCancelled => "Cancelled",
            Self::MergeableChecksPending => "Checks pending",
            Self::MergeableChecksPassed | Self::Mergeable => "Able to merge",
            Self::ChecksPassed => "Checks passed",
            Self::Checking => "Checking",
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Merged
            | Self::Draft
            | Self::StatusUnavailable
            | Self::ChecksCancelled
            | Self::Checking => Tone::Neutral,
            Self::Closed
            | Self::ChangesRequested
            | Self::Conflicts
            | Self::Blocked
            | Self::MergeableChecksFailed => Tone::Danger,
            Self::ReviewRequired
            | Self::MergeQueue
            | Self::MergeQueueAutoMergeOn
            | Self::Behind
            | Self::MergeableChecksPending => Tone::Warning,
            Self::MergeableChecksPassed | Self::Mergeable | Self::ChecksPassed => Tone::Success,
        }
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Merged => "This pull request is already merged",
            Self::Closed => "This pull request is closed",
            Self::Draft => "This pull request is still a draft",
            Self::ReviewRequired => {
                "GitHub requires review approval before this pull request can merge"
            }
            Self::ChangesRequested => "GitHub reports requested changes on this pull request",
            Self::Conflicts => "GitHub reports merge conflicts",
            Self::MergeQueue | Self::MergeQueueAutoMergeOn => {
                "This base branch uses GitHub merge queue"
            }
            Self::StatusUnavailable => "Merge status is unavailable for this PR",
            Self::Behind => "Update the branch before merging",
            Self::Blocked => "GitHub reports this pull request is blocked",
            Self::MergeableChecksFailed => "GitHub says this PR can merge, but some checks failed",
            Self::ChecksCancelled => "Cancelled",
            Self::MergeableChecksPending => {
                "GitHub says this PR can merge, but checks are still running"
            }
            Self::MergeableChecksPassed => "GitHub says this PR can merge and checks passed",
            Self::Mergeable => "GitHub says this PR can merge",
            Self::ChecksPassed => {
                "Checks passed. Merge eligibility will be checked again before merging."
            }
            Self::Checking => "GitHub is still computing this pull request merge status",
        }
    }
}

/// The colour that stands for where a pull request is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoMerge {
    Disable,
    MergeWhenReady,
    Enable,
}

impl AutoMerge {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Disable => "Disable auto-merge",
            Self::MergeWhenReady => "Merge when ready",
            Self::Enable => "Enable auto-merge",
        }
    }
}

/// What the button of a way to merge says.
pub fn method_label(method: &str) -> &'static str {
    match method {
        "SQUASH" => "Squash and merge",
        "REBASE" => "Rebase and merge",
        _ => "Create merge commit",
    }
}

pub const VIEWER_MERGE_DENIED: &str = "Your GitHub account can't merge into this repository";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub kind: Kind,
    pub direct_merge: bool,
    pub auto_merge: Option<AutoMerge>,
    /// The pull request could be merged, but the viewer has no write access.
    pub viewer_denied: bool,
}

impl Decision {
    /// Why the merge cannot be had.
    pub const fn tooltip(self) -> &'static str {
        if self.viewer_denied {
            VIEWER_MERGE_DENIED
        } else {
            self.kind.tooltip()
        }
    }
}

/// The checks as one: what failed, then what still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Failed,
    Cancelled,
    Pending,
    Passed,
    Neutral,
}

pub fn outcome(checks: impl IntoIterator<Item = State>) -> Option<Outcome> {
    let all: Vec<State> = checks.into_iter().collect();
    let has = |state| all.contains(&state);
    if all.is_empty() {
        None
    } else if has(State::Failed) {
        Some(Outcome::Failed)
    } else if has(State::Running) {
        Some(Outcome::Pending)
    } else if has(State::Cancelled) {
        Some(Outcome::Cancelled)
    } else if has(State::Passed) {
        Some(Outcome::Passed)
    } else {
        Some(Outcome::Neutral)
    }
}

fn can_auto_merge(state: &str, standing: &Standing) -> bool {
    if state != "OPEN" {
        return false;
    }
    if standing.auto_merge {
        return true;
    }
    if standing.conflicting() || standing.status == "DIRTY" {
        return false;
    }
    if standing.merge_queue {
        return true;
    }
    // Missing metadata is no sign of a requirement that is not met.
    standing.status != "UNSTABLE"
        && standing.auto_merge_allowed != Some(false)
        && (matches!(
            standing.review_decision.as_str(),
            "REVIEW_REQUIRED" | "CHANGES_REQUESTED"
        ) || matches!(standing.status.as_str(), "BLOCKED" | "BEHIND"))
}

fn kind(state: &str, draft: bool, standing: &Standing, checks: Option<Outcome>) -> Kind {
    match state {
        "MERGED" => return Kind::Merged,
        "CLOSED" => return Kind::Closed,
        _ => {}
    }
    if draft {
        return Kind::Draft;
    }
    match standing.review_decision.as_str() {
        "REVIEW_REQUIRED" => return Kind::ReviewRequired,
        "CHANGES_REQUESTED" => return Kind::ChangesRequested,
        _ => {}
    }
    if standing.conflicting() || standing.status == "DIRTY" {
        return Kind::Conflicts;
    }
    if standing.merge_queue {
        return if standing.auto_merge {
            Kind::MergeQueueAutoMergeOn
        } else {
            Kind::MergeQueue
        };
    }
    let passed = checks == Some(Outcome::Passed);
    if standing.mergeable.is_empty() && standing.status.is_empty() {
        return if passed {
            Kind::ChecksPassed
        } else {
            Kind::StatusUnavailable
        };
    }
    match standing.status.as_str() {
        "BEHIND" => return Kind::Behind,
        "BLOCKED" => return Kind::Blocked,
        _ => {}
    }
    if standing.mergeable == "MERGEABLE"
        || matches!(standing.status.as_str(), "CLEAN" | "UNSTABLE" | "HAS_HOOKS")
    {
        return match checks {
            Some(Outcome::Failed) => Kind::MergeableChecksFailed,
            Some(Outcome::Cancelled) => Kind::ChecksCancelled,
            Some(Outcome::Pending) => Kind::MergeableChecksPending,
            Some(Outcome::Passed) => Kind::MergeableChecksPassed,
            Some(Outcome::Neutral) | None => Kind::Mergeable,
        };
    }
    if passed {
        Kind::ChecksPassed
    } else {
        Kind::Checking
    }
}

/// `state` is `OPEN`, `CLOSED` or `MERGED`.
pub fn resolve(state: &str, draft: bool, standing: &Standing, checks: Option<Outcome>) -> Decision {
    let kind = kind(state, draft, standing, checks);
    let allows = matches!(
        kind,
        Kind::MergeableChecksFailed
            | Kind::ChecksCancelled
            | Kind::MergeableChecksPending
            | Kind::MergeableChecksPassed
            | Kind::Mergeable
            | Kind::ChecksPassed
    );
    let how = if standing.auto_merge {
        AutoMerge::Disable
    } else if standing.merge_queue {
        AutoMerge::MergeWhenReady
    } else {
        AutoMerge::Enable
    };
    let auto = (!draft && can_auto_merge(state, standing)).then_some(how);
    // Only a known lack of write access stands in the way.
    let cannot = standing.viewer_can_merge == Some(false);
    let auto_denied = cannot && auto.is_some_and(|auto| auto != AutoMerge::Disable);
    Decision {
        kind,
        direct_merge: allows && !cannot,
        auto_merge: if auto_denied { None } else { auto },
        viewer_denied: cannot && (allows || auto_denied),
    }
}

/// The ways to merge, the default first: what the repository allows of squash, merge and rebase, as `gh` names them.
/// All three when it did not say.
pub fn methods(allowed: &[&'static str], default: Option<&str>) -> Vec<&'static str> {
    let mut found: Vec<&'static str> = ["SQUASH", "MERGE", "REBASE"]
        .into_iter()
        .filter(|method| allowed.is_empty() || allowed.contains(method))
        .collect();
    found.sort_by_key(|method| Some(*method) != default);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standing(mergeable: &str, status: &str) -> Standing {
        Standing {
            mergeable: mergeable.to_owned(),
            status: status.to_owned(),
            ..Standing::default()
        }
    }

    fn open(standing: &Standing, checks: Option<Outcome>) -> Decision {
        resolve("OPEN", false, standing, checks)
    }

    #[test]
    fn what_stands_in_the_way_is_named_and_no_merge_is_offered() {
        let conflicting = open(&standing("CONFLICTING", "DIRTY"), Some(Outcome::Passed));
        assert_eq!(conflicting.kind, Kind::Conflicts);
        assert!(!conflicting.direct_merge && conflicting.auto_merge.is_none());
        let waiting = Standing {
            review_decision: "REVIEW_REQUIRED".to_owned(),
            ..standing("MERGEABLE", "BLOCKED")
        };
        let waiting = open(&waiting, None);
        assert_eq!(waiting.kind, Kind::ReviewRequired);
        assert_eq!(waiting.auto_merge, Some(AutoMerge::Enable));
        assert!(!waiting.direct_merge);
        let behind = open(&standing("MERGEABLE", "BEHIND"), None);
        assert_eq!(behind.kind, Kind::Behind);
        let draft = resolve("OPEN", true, &standing("MERGEABLE", "BLOCKED"), None);
        assert_eq!((draft.kind, draft.auto_merge), (Kind::Draft, None));
    }

    #[test]
    fn a_mergeable_one_is_told_apart_by_its_checks() {
        let clean = standing("MERGEABLE", "CLEAN");
        for (checks, kind) in [
            (None, Kind::Mergeable),
            (Some(Outcome::Passed), Kind::MergeableChecksPassed),
            (Some(Outcome::Pending), Kind::MergeableChecksPending),
            (Some(Outcome::Failed), Kind::MergeableChecksFailed),
            (Some(Outcome::Cancelled), Kind::ChecksCancelled),
        ] {
            let decided = open(&clean, checks);
            assert_eq!(decided.kind, kind);
            assert!(decided.direct_merge);
        }
        assert_eq!(
            open(&Standing::default(), None).kind,
            Kind::StatusUnavailable
        );
        assert_eq!(
            open(&standing("UNKNOWN", "UNKNOWN"), None).kind,
            Kind::Checking
        );
    }

    #[test]
    fn who_cannot_write_is_offered_nothing_but_turning_auto_merge_off() {
        let denied = Standing {
            viewer_can_merge: Some(false),
            ..standing("MERGEABLE", "BLOCKED")
        };
        let decided = open(&denied, None);
        assert_eq!(decided.auto_merge, None);
        assert_eq!(decided.tooltip(), VIEWER_MERGE_DENIED);
        let on = Standing {
            auto_merge: true,
            ..denied
        };
        assert_eq!(open(&on, None).auto_merge, Some(AutoMerge::Disable));
    }

    #[test]
    fn a_merge_queue_takes_the_place_of_merging() {
        let queued = Standing {
            merge_queue: true,
            ..standing("MERGEABLE", "CLEAN")
        };
        let decided = open(&queued, None);
        assert_eq!(decided.kind, Kind::MergeQueue);
        assert_eq!(decided.auto_merge, Some(AutoMerge::MergeWhenReady));
        assert!(!decided.direct_merge);
    }

    #[test]
    fn methods_start_with_the_default_of_the_viewer() {
        assert_eq!(methods(&[], None), ["SQUASH", "MERGE", "REBASE"]);
        assert_eq!(
            methods(&["MERGE", "REBASE"], Some("REBASE")),
            ["REBASE", "MERGE"]
        );
        assert_eq!(methods(&["MERGE"], Some("SQUASH")), ["MERGE"]);
    }
}
