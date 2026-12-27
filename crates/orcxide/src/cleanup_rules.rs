// The rules, their order and what they protect follow Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/workspace-cleanup/workspace-cleanup-policy.ts
//   src/shared/workspace-cleanup/workspace-cleanup-evaluation.ts
//   src/shared/workspace-cleanup/workspace-cleanup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which rule of the automatic cleanup would remove a worktree, and why it stays otherwise.

use orcxide_core::{Loss, State};

/// The most days a rule can wait.
pub const MAX_DAYS: u32 = 3650;

/// A worktree touched this recently may still be in use: a merged branch just checked out to read it.
const GRACE_SECONDS: u64 = 3600;

/// The rules that apply to the workspaces of one project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Rules {
    /// Those a bot had made for a worker that is released.
    pub bot_workspaces: bool,
    /// Those whose commits reached the base by a squash or a rebase.
    pub merged: bool,
    /// Those made for a worker of the orchestration that is released.
    pub orchestration_workers: bool,
    /// Those made for a run of an automation that is over.
    pub automation_runs: bool,
    /// Those with no commit ahead of the base, left alone for these days.
    pub unchanged: Option<u32>,
    /// Those left alone for these days.
    pub inactive: Option<u32>,
    /// Whether files that git ignores may go with a workspace.
    pub delete_ignored: bool,
}

impl Rules {
    pub const fn any(self) -> bool {
        self.bot_workspaces
            || self.merged
            || self.orchestration_workers
            || self.automation_runs
            || self.unchanged.is_some()
            || self.inactive.is_some()
    }

    /// Whether a rule is on in these that is off in `old`.
    pub fn switches_on(self, old: Self) -> bool {
        let timed = |new: Option<u32>, old: Option<u32>| new.is_some() && old.is_none();
        (self.bot_workspaces && !old.bot_workspaces)
            || (self.merged && !old.merged)
            || (self.orchestration_workers && !old.orchestration_workers)
            || (self.automation_runs && !old.automation_runs)
            || timed(self.unchanged, old.unchanged)
            || timed(self.inactive, old.inactive)
    }

    /// Whether going from `old` to these can remove more than before.
    pub fn widens(self, old: Self) -> bool {
        let shorter = |new: Option<u32>, old: Option<u32>| matches!((new, old), (Some(new), Some(old)) if new < old);
        self.switches_on(old)
            || shorter(self.unchanged, old.unchanged)
            || shorter(self.inactive, old.inactive)
            || (self.delete_ignored && !old.delete_ignored)
    }
}

/// What a worktree was made for, when that is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Made {
    Bot,
    Coordinator,
    /// A run of an automation.
    Automation,
}

/// What is known of a worktree that could go.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    pub pinned: bool,
    /// A terminal, an agent, a program, review notes or an unsaved file is in it.
    pub in_use: bool,
    /// Absent when git could not say.
    pub state: Option<State>,
    pub loss: Option<&'a Loss>,
    /// Its commits are all in the base already, under other names.
    pub landed: bool,
    pub made: Option<Made>,
}

/// The rule that removes a worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    BotWorkspace,
    Merged,
    AutomationRun,
    OrchestrationWorker,
    Unchanged,
    Inactive,
}

/// Why a worktree stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    RulesOff,
    Pinned,
    NoRuleMatched,
    /// Of the days that the nearest rule waits, these have passed.
    Waiting(u64, u32),
    RecentlyActive,
    InUse,
    Unknown,
    Changes,
    Unmerged,
    Ignored,
}

/// The first rule that matches, or how long the nearest one still waits.
fn matched(rules: Rules, facts: &Facts, state: State) -> Result<Reason, Kept> {
    let committed = state.ahead > 0;
    let at_once = [
        (
            rules.bot_workspaces && facts.made == Some(Made::Bot),
            Reason::BotWorkspace,
        ),
        (rules.merged && committed && facts.landed, Reason::Merged),
        (
            rules.automation_runs && facts.made == Some(Made::Automation),
            Reason::AutomationRun,
        ),
        (
            rules.orchestration_workers && facts.made == Some(Made::Coordinator),
            Reason::OrchestrationWorker,
        ),
    ];
    if let Some(&(_, reason)) = at_once.iter().find(|(holds, _)| *holds) {
        return Ok(reason);
    }
    let timed = [
        (rules.unchanged.filter(|_| !committed), Reason::Unchanged),
        (rules.inactive, Reason::Inactive),
    ];
    let elapsed = state.idle_seconds / 86_400;
    let mut nearest: Option<u32> = None;
    for (days, reason) in timed {
        let Some(days) = days else { continue };
        if state.idle_seconds >= u64::from(days) * 86_400 {
            return Ok(reason);
        }
        nearest = Some(nearest.map_or(days, |other| other.min(days)));
    }
    Err(nearest.map_or(Kept::NoRuleMatched, |days| Kept::Waiting(elapsed, days)))
}

/// The rule that would remove it now, or why it stays.
pub fn evaluate(rules: Rules, facts: &Facts) -> Result<Reason, Kept> {
    if !rules.any() {
        return Err(Kept::RulesOff);
    }
    if facts.pinned {
        return Err(Kept::Pinned);
    }
    let (Some(state), Some(loss)) = (facts.state, facts.loss) else {
        return Err(Kept::Unknown);
    };
    let reason = matched(rules, facts, state)?;
    let timed = matches!(reason, Reason::Unchanged | Reason::Inactive);
    if !timed && state.idle_seconds < GRACE_SECONDS {
        return Err(Kept::RecentlyActive);
    }
    if facts.in_use {
        return Err(Kept::InUse);
    }
    if state.changed || !loss.changed.is_empty() || !loss.untracked.is_empty() {
        return Err(Kept::Changes);
    }
    // `commits` also counts when there is no branch to compare with, as for a detached `HEAD`.
    if loss.commits > 0 || (state.ahead > 0 && reason != Reason::Merged) {
        return Err(Kept::Unmerged);
    }
    // As in Orca, a finished workspace of a bot goes with its ignored files.
    if !rules.delete_ignored && reason != Reason::BotWorkspace && !loss.ignored.is_empty() {
        return Err(Kept::Ignored);
    }
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(ahead: u64, idle_seconds: u64) -> State {
        State {
            changed: false,
            ahead,
            idle_seconds,
        }
    }

    fn facts(state: State, loss: &Loss) -> Facts<'_> {
        Facts {
            pinned: false,
            in_use: false,
            state: Some(state),
            loss: Some(loss),
            landed: false,
            made: None,
        }
    }

    const DAY: u64 = 86_400;

    #[test]
    fn each_kind_has_its_own_rule() {
        let loss = Loss::default();
        let off = Rules::default();
        let fresh = facts(state(0, 2 * DAY), &loss);
        assert_eq!(evaluate(off, &fresh), Err(Kept::RulesOff));
        let merged = Rules {
            merged: true,
            ..off
        };
        let squashed = Facts {
            landed: true,
            ..facts(state(2, DAY), &loss)
        };
        assert_eq!(evaluate(merged, &squashed), Ok(Reason::Merged));
        assert_eq!(evaluate(merged, &fresh), Err(Kept::NoRuleMatched));
        let unchanged = Rules {
            unchanged: Some(1),
            ..off
        };
        assert_eq!(evaluate(unchanged, &fresh), Ok(Reason::Unchanged));
        assert_eq!(evaluate(unchanged, &squashed), Err(Kept::NoRuleMatched));
        let inactive = Rules {
            inactive: Some(30),
            ..off
        };
        assert_eq!(evaluate(inactive, &fresh), Err(Kept::Waiting(2, 30)));
        for (rule, made, reason) in [
            (
                Rules {
                    bot_workspaces: true,
                    ..off
                },
                Made::Bot,
                Reason::BotWorkspace,
            ),
            (
                Rules {
                    orchestration_workers: true,
                    ..off
                },
                Made::Coordinator,
                Reason::OrchestrationWorker,
            ),
            (
                Rules {
                    automation_runs: true,
                    ..off
                },
                Made::Automation,
                Reason::AutomationRun,
            ),
        ] {
            assert_eq!(evaluate(rule, &fresh), Err(Kept::NoRuleMatched));
            let worker = Facts {
                made: Some(made),
                ..fresh
            };
            assert_eq!(evaluate(rule, &worker), Ok(reason));
        }
    }

    #[test]
    fn what_would_be_lost_keeps_a_workspace() {
        let clean = Loss::default();
        let rules = Rules {
            merged: true,
            inactive: Some(1),
            ..Rules::default()
        };
        let old = facts(state(0, 2 * DAY), &clean);
        assert_eq!(evaluate(rules, &old), Ok(Reason::Inactive));
        let used = Facts {
            in_use: true,
            ..old
        };
        assert_eq!(evaluate(rules, &used), Err(Kept::InUse));
        let pinned = Facts {
            pinned: true,
            ..old
        };
        assert_eq!(evaluate(rules, &pinned), Err(Kept::Pinned));
        let ahead = facts(state(1, 2 * DAY), &clean);
        assert_eq!(evaluate(rules, &ahead), Err(Kept::Unmerged));
        let dirty = Loss {
            untracked: vec!["notes".to_owned()],
            ..Loss::default()
        };
        assert_eq!(
            evaluate(rules, &facts(state(0, 2 * DAY), &dirty)),
            Err(Kept::Changes)
        );
        let ignoring = Loss {
            ignored: vec![".env".to_owned()],
            ..Loss::default()
        };
        let env = facts(state(0, 2 * DAY), &ignoring);
        assert_eq!(evaluate(rules, &env), Err(Kept::Ignored));
        let allowed = Rules {
            delete_ignored: true,
            ..rules
        };
        assert_eq!(evaluate(allowed, &env), Ok(Reason::Inactive));
        let detached = Loss {
            commits: 1,
            ..Loss::default()
        };
        let landed = Facts {
            landed: true,
            ..facts(state(1, DAY), &detached)
        };
        assert_eq!(evaluate(rules, &landed), Err(Kept::Unmerged));
        let just = Facts {
            landed: true,
            ..facts(state(1, 60), &clean)
        };
        assert_eq!(evaluate(rules, &just), Err(Kept::RecentlyActive));
    }

    fn bot(state: State, loss: &Loss) -> Facts<'_> {
        Facts {
            made: Some(Made::Bot),
            ..facts(state, loss)
        }
    }

    /// The rule that is on before it is chosen.
    #[test]
    fn by_default_only_a_finished_bot_workspace_that_loses_nothing_goes() {
        let rules =
            crate::config::CleanupConfig::default().rules(std::path::Path::new("/repository"));
        let clean = Loss::default();
        assert_eq!(
            evaluate(rules, &bot(state(0, 2 * DAY), &clean)),
            Ok(Reason::BotWorkspace)
        );
        for dirty in [
            Loss {
                changed: vec!["edited".to_owned()],
                ..Loss::default()
            },
            Loss {
                untracked: vec!["notes".to_owned()],
                ..Loss::default()
            },
        ] {
            assert_eq!(
                evaluate(rules, &bot(state(0, 2 * DAY), &dirty)),
                Err(Kept::Changes)
            );
        }
        assert_eq!(
            evaluate(rules, &bot(state(1, 2 * DAY), &clean)),
            Err(Kept::Unmerged)
        );
        let detached = Loss {
            commits: 1,
            ..Loss::default()
        };
        assert_eq!(
            evaluate(rules, &bot(state(0, 2 * DAY), &detached)),
            Err(Kept::Unmerged)
        );
        // Nor anyone else's.
        assert!(evaluate(rules, &facts(state(0, 2 * DAY), &clean)).is_err());
    }

    #[test]
    fn what_can_remove_more_is_told_apart() {
        let rules = Rules {
            inactive: Some(30),
            ..Rules::default()
        };
        let off = Rules::default();
        assert!(rules.widens(off) && !off.widens(rules));
        let sooner = Rules {
            inactive: Some(7),
            ..rules
        };
        assert!(sooner.widens(rules) && !rules.widens(sooner));
        let unprotected = Rules {
            delete_ignored: true,
            ..rules
        };
        assert!(unprotected.widens(rules) && !rules.widens(unprotected));
    }
}
