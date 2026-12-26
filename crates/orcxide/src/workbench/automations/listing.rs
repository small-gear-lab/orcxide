// Which automations the search and the filters leave, and what the page says when they leave none, follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/renderer/src/components/automations/listing/automation-list-view.ts
//   src/renderer/src/components/automations/listing/automation-list-search.ts
//   src/renderer/src/components/automations/listing/automation-list-last-run.ts
//   src/renderer/src/components/automations/listing/automation-list-empty-state.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The search and the filters of the page of the automations.

use crate::automations::{Automation, Ended, Outcome, Run};

/// Which by whether they are switched on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    All,
    Enabled,
    Paused,
}

impl Status {
    pub(super) const ALL: [(Self, &'static str, &'static str); 3] = [
        (Self::All, "status-all", "All"),
        (Self::Enabled, "status-enabled", "Enabled"),
        (Self::Paused, "status-paused", "Paused"),
    ];
}

/// Which by how the last run went.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum LastRun {
    #[default]
    All,
    Failed,
    Succeeded,
    Never,
}

impl LastRun {
    pub(super) const ALL: [(Self, &'static str, &'static str); 4] = [
        (Self::All, "last-all", "All"),
        (Self::Failed, "last-failed", "Failed"),
        (Self::Succeeded, "last-succeeded", "Succeeded"),
        (Self::Never, "last-never", "Never"),
    ];
}

#[derive(Debug, Default, Clone)]
pub(super) struct Filter {
    pub(super) status: Status,
    pub(super) last_run: LastRun,
    /// Only those of this agent.
    pub(super) agent: Option<String>,
}

impl Filter {
    pub(super) const fn narrows(&self) -> bool {
        !matches!(self.status, Status::All)
            || !matches!(self.last_run, LastRun::All)
            || self.agent.is_some()
    }

    /// Whether `automation`, whose newest run is `last`, is listed.
    fn takes(&self, automation: &Automation, last: Option<&Run>) -> bool {
        let status = match self.status {
            Status::All => true,
            Status::Enabled => !automation.paused,
            Status::Paused => automation.paused,
        };
        let failed = |run: &Run| {
            matches!(run.outcome, Outcome::Failed(_) | Outcome::Missed)
                || run.ended == Some(Ended::Failed)
        };
        let succeeded = |run: &Run| {
            matches!(run.outcome, Outcome::Asked) || run.ended == Some(Ended::Completed)
        };
        let last_run = match self.last_run {
            LastRun::All => true,
            LastRun::Failed => last.is_some_and(failed),
            LastRun::Succeeded => last.is_some_and(succeeded),
            LastRun::Never => last.is_none(),
        };
        let agent = self
            .agent
            .as_ref()
            .is_none_or(|agent| *agent == automation.agent);
        status && last_run && agent
    }
}

/// At most so much of a prompt is searched, as in Orca.
const PROMPT_SEARCHED: usize = 2048;

/// Whether the name, the agent, the directory or the start of the prompt has `query`.
fn found(automation: &Automation, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    let prompt: String = automation.prompt.chars().take(PROMPT_SEARCHED).collect();
    query.is_empty()
        || has(&automation.name)
        || has(&automation.agent)
        || has(&automation.directory.to_string_lossy())
        || has(&prompt)
}

/// Whether it is listed with this filter and this search.
pub(super) fn listed(
    automation: &Automation,
    last: Option<&Run>,
    filter: &Filter,
    query: &str,
) -> bool {
    filter.takes(automation, last) && found(automation, &query.trim().to_lowercase())
}

/// What is said when nothing of what there is is listed.
pub(super) const fn none_listed(query: &str) -> &'static str {
    if query.is_empty() {
        "No automations match your filters"
    } else {
        "No automations match your search"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::Cause;

    #[test]
    fn the_search_and_the_filters_leave_what_fits_all_of_them() {
        let automation: Automation = serde_json::from_str(
            r#"{"name":"Nightly tidy","schedule":"0 3 * * *","agent":"claude","directory":"/work/Shop",
                "prompt":"Review the queue","precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        let takes = |filter: &Filter, last: Option<&Run>, query: &str| {
            listed(&automation, last, filter, query)
        };
        let all = Filter::default();
        assert!(!all.narrows());
        for query in ["", "NIGHTLY", "shop", "the queue", "claude"] {
            assert!(takes(&all, None, query), "{query}");
        }
        assert!(!takes(&all, None, "codex"));
        let paused = Filter {
            status: Status::Paused,
            ..Filter::default()
        };
        assert!(paused.narrows() && !takes(&paused, None, ""));
        let last = |last_run| Filter {
            last_run,
            ..Filter::default()
        };
        assert!(takes(&last(LastRun::Never), None, ""));
        let mut run = Run::new(1, Outcome::Started(1), Cause::Manual);
        assert!(!takes(&last(LastRun::Never), Some(&run), ""));
        assert!(!takes(&last(LastRun::Succeeded), Some(&run), ""));
        run.ended = Some(Ended::Completed);
        assert!(takes(&last(LastRun::Succeeded), Some(&run), ""));
        assert!(!takes(&last(LastRun::Failed), Some(&run), ""));
        run.ended = Some(Ended::Failed);
        assert!(takes(&last(LastRun::Failed), Some(&run), ""));
        let codex = Filter {
            agent: Some("codex".to_owned()),
            ..Filter::default()
        };
        assert!(!takes(&codex, None, ""));
    }
}
