// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/shared/gitlab/gitlab-mr-merge-state.ts
//   src/main/gitlab/requests/gitlab-response-mapping.ts
//   src/renderer/src/components/right-sidebar/hosted-review/provider-actions/gitlab-mr-merge-state.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Whether a merge request of GitLab can be merged, and what stands in the way.

use serde_json::Value;

/// What GitLab says of an open merge request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Draft,
    Conflicts,
    ApprovalRequired,
    ChangesRequested,
    UnresolvedThreads,
    ChecksMustPass,
    ChecksRunning,
    Behind,
    Checking,
    Blocked,
    UnreportedChecksFailed,
    Unreported,
    MergeableChecksFailed,
    MergeableChecksPending,
    Mergeable,
}

impl Kind {
    pub const fn direct_merge(self) -> bool {
        matches!(
            self,
            Self::MergeableChecksFailed | Self::MergeableChecksPending | Self::Mergeable
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Draft => "Draft",
            Self::Conflicts => "Conflicts",
            Self::ApprovalRequired => "Approval required",
            Self::ChangesRequested => "Changes requested",
            Self::UnresolvedThreads => "Unresolved threads",
            Self::ChecksMustPass => "Checks must pass",
            Self::ChecksRunning | Self::MergeableChecksPending => "Checks pending",
            Self::Behind => "Behind",
            Self::Checking | Self::Unreported => "Checking",
            Self::Blocked => "Blocked",
            Self::UnreportedChecksFailed | Self::MergeableChecksFailed => "Checks failed",
            Self::Mergeable => "Able to merge",
        }
    }

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Draft => "This merge request is still a draft",
            Self::Conflicts => "GitLab reports merge conflicts",
            Self::ApprovalRequired => "GitLab requires approval before this MR can merge",
            Self::ChangesRequested => "A reviewer requested changes on this merge request",
            Self::UnresolvedThreads => {
                "GitLab requires unresolved discussions to be resolved before merge"
            }
            Self::ChecksMustPass => {
                "GitLab requires the pipeline to succeed before this MR can merge"
            }
            Self::ChecksRunning => "The pipeline is still running",
            Self::Behind => "Update the branch before merging",
            Self::Checking => "GitLab is still computing this merge request status",
            Self::Blocked => "GitLab reports this merge request is blocked",
            Self::UnreportedChecksFailed | Self::Unreported => {
                "GitLab has not reported a final merge status"
            }
            Self::MergeableChecksFailed => {
                "GitLab says this MR can merge, but some pipeline jobs failed"
            }
            Self::MergeableChecksPending => {
                "GitLab says this MR can merge, but the pipeline is still running"
            }
            Self::Mergeable => "GitLab says this MR can merge",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pipeline {
    Failed,
    Pending,
    Other,
}

fn pipeline(merge: &Value, ready: bool) -> Pipeline {
    let pipeline = if merge["head_pipeline"].is_object() {
        &merge["head_pipeline"]
    } else {
        &merge["pipeline"]
    };
    match pipeline["status"].as_str().unwrap_or_default() {
        "failed" => Pipeline::Failed,
        // A manual stage of a request that can be merged leaves nothing outstanding.
        "manual" if ready => Pipeline::Other,
        "created"
        | "pending"
        | "running"
        | "manual"
        | "scheduled"
        | "waiting_for_resource"
        | "waiting_for_callback"
        | "preparing" => Pipeline::Pending,
        _ => Pipeline::Other,
    }
}

/// What the API says of one open merge request comes to.
pub fn resolve(merge: &Value, draft: bool) -> Kind {
    if draft {
        return Kind::Draft;
    }
    let detailed = merge["detailed_merge_status"].as_str();
    // A request without commits is marked unmergeable, but has nothing to conflict.
    let no_diff = merge.get("changes_count").is_some_and(Value::is_null);
    let conflicting = !no_diff
        && (merge["has_conflicts"] == true
            || matches!(detailed, Some("broken_status" | "conflict")));
    // Old instances only say `merge_status`.
    let ready = detailed == Some("mergeable")
        || (detailed.is_none() && merge["merge_status"] == "can_be_merged");
    if conflicting {
        return Kind::Conflicts;
    }
    let pipeline = pipeline(merge, ready && detailed.is_some());
    if ready {
        return match pipeline {
            Pipeline::Failed => Kind::MergeableChecksFailed,
            Pipeline::Pending => Kind::MergeableChecksPending,
            Pipeline::Other => Kind::Mergeable,
        };
    }
    match detailed.unwrap_or_default().to_lowercase().as_str() {
        "not_approved" => Kind::ApprovalRequired,
        "requested_changes" => Kind::ChangesRequested,
        "discussions_not_resolved" => Kind::UnresolvedThreads,
        "ci_must_pass" | "security_policy_pipeline_check" => Kind::ChecksMustPass,
        "ci_still_running" => Kind::ChecksRunning,
        "need_rebase" => Kind::Behind,
        "draft_status" => Kind::Draft,
        "checking" | "unchecked" | "preparing" | "approvals_syncing" => Kind::Checking,
        "blocked_status"
        | "policies_denied"
        | "external_status_checks"
        | "security_policy_violations"
        | "locked_paths"
        | "locked_lfs_files"
        | "jira_association_missing"
        | "title_regex"
        | "not_open"
        | "merge_request_blocked"
        | "status_checks_must_pass"
        | "commits_status"
        | "merge_time" => Kind::Blocked,
        _ if pipeline == Pipeline::Failed => Kind::UnreportedChecksFailed,
        _ => Kind::Unreported,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_what_gitlab_calls_mergeable_can_be_merged() {
        let ready = json!({"detailed_merge_status": "mergeable",
            "head_pipeline": {"status": "manual"}});
        assert_eq!(resolve(&ready, false), Kind::Mergeable);
        assert_eq!(resolve(&ready, true), Kind::Draft);
        let failed = json!({"detailed_merge_status": "mergeable",
            "head_pipeline": {"status": "failed"}});
        assert_eq!(resolve(&failed, false), Kind::MergeableChecksFailed);
        let waiting = json!({"detailed_merge_status": "not_approved"});
        assert_eq!(resolve(&waiting, false), Kind::ApprovalRequired);
        assert!(!resolve(&waiting, false).direct_merge());
        let clash = json!({"has_conflicts": true, "changes_count": "3"});
        assert_eq!(resolve(&clash, false), Kind::Conflicts);
        let empty = json!({"has_conflicts": true, "changes_count": null});
        assert_eq!(resolve(&empty, false), Kind::Unreported);
        let old = json!({"merge_status": "can_be_merged"});
        assert_eq!(resolve(&old, false), Kind::Mergeable);
    }
}
