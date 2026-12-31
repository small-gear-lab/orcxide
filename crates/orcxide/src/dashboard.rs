// The lanes of the dashboard, what its cards say, how they are searched and filtered, and how old they are said to
// be follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/agent-status/presentation/dashboard-snapshot.ts
//   src/renderer/src/components/dashboard/snapshot/dashboard-card-bucket.ts
//   src/renderer/src/components/dashboard/board/agent-board-filtering.ts
//   src/renderer/src/components/dashboard/board/agent-board-projection.ts
//   src/renderer/src/components/dashboard/board/AgentKanbanCard.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The cards of the Agent Dashboard, apart from where they are drawn.

use std::collections::BTreeSet;

use crate::status::Status;

/// A working agent that said nothing for this long is taken to have gone quiet, in seconds.
pub const STALE_AFTER: u64 = 30 * 60;

/// A column of the board, in the order of the columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bucket {
    Attention,
    Working,
    Done,
    Idle,
}

impl Bucket {
    pub const ALL: [Self; 4] = [Self::Attention, Self::Working, Self::Done, Self::Idle];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Attention => "Needs You",
            Self::Working => "Working",
            Self::Done => "Done",
            Self::Idle => "Idle",
        }
    }

    /// The column of an agent with `status`, `quiet` seconds after it last said something.
    pub const fn of(status: Status, quiet: u64) -> Self {
        match status {
            Status::Waiting => Self::Attention,
            Status::Working if quiet >= STALE_AFTER => Self::Idle,
            Status::Working => Self::Working,
            Status::Done | Status::Failed => Self::Done,
            Status::Running => Self::Idle,
        }
    }
}

/// The state of the pull request of a card, as the filter has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Review {
    Open,
    Draft,
    Merged,
    Closed,
    None,
}

impl Review {
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::Draft,
        Self::Merged,
        Self::Closed,
        Self::None,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Draft => "Draft",
            Self::Merged => "Merged",
            Self::Closed => "Closed",
            Self::None => "No review",
        }
    }
}

/// What a card says of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card<K> {
    pub key: K,
    /// The name of the agent, as `Claude Code`.
    pub agent: String,
    pub bucket: Bucket,
    pub status: Status,
    /// It works only in that it monitors a background task.
    pub monitoring: bool,
    /// What the conversation is called, when it is called anything.
    pub conversation: Option<String>,
    /// The first request.
    pub task: Option<String>,
    pub asked: Option<String>,
    pub answered: Option<String>,
    /// What it asks, when it wants the user.
    pub ask: Option<String>,
    pub project: String,
    pub workspace: String,
    /// Where the work of its workspace stands.
    pub stage: Option<String>,
    pub review: Option<(u64, Review)>,
    /// The kinds of its subagents.
    pub subagents: Vec<String>,
    /// Seconds since 1970, or nothing when it is not known.
    pub started: u64,
    pub finished: Option<u64>,
    pub changed: u64,
    pub unseen: bool,
}

impl<K> Card<K> {
    /// The heading, and whether the workspace is still to be named under it.
    pub fn heading(&self) -> (&str, bool) {
        self.conversation
            .as_ref()
            .map_or((&self.workspace, false), |name| (name, true))
    }

    pub fn review_state(&self) -> Review {
        self.review.map_or(Review::None, |(_, state)| state)
    }

    /// Since when its age is counted: from its end, when it has one.
    pub fn since(&self) -> u64 {
        self.finished.unwrap_or(self.started)
    }

    fn text(&self) -> String {
        let review = self.review.map(|(number, _)| format!("#{number}"));
        let parts = [
            Some(&self.workspace),
            Some(&self.project),
            Some(&self.agent),
            self.conversation.as_ref(),
            self.task.as_ref(),
            self.asked.as_ref(),
            self.answered.as_ref(),
            self.ask.as_ref(),
            review.as_ref(),
        ];
        parts
            .into_iter()
            .flatten()
            .chain(&self.subagents)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
}

/// What narrows the cards down; an empty set lets everything through.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    pub projects: BTreeSet<String>,
    pub stages: BTreeSet<String>,
    pub reviews: BTreeSet<Review>,
}

impl Filters {
    pub fn count(&self) -> usize {
        self.projects.len() + self.stages.len() + self.reviews.len()
    }

    pub fn matches<K>(&self, card: &Card<K>, search: &str) -> bool {
        let search = search.trim().to_lowercase();
        (search.is_empty() || card.text().contains(&search))
            && (self.projects.is_empty() || self.projects.contains(&card.project))
            && (self.stages.is_empty()
                || card.stage.as_ref().is_some_and(|s| self.stages.contains(s)))
            && (self.reviews.is_empty() || self.reviews.contains(&card.review_state()))
    }
}

/// Put `value` into the set, or take it out.
pub fn toggle<T: Ord>(set: &mut BTreeSet<T>, value: T) {
    if !set.remove(&value) {
        set.insert(value);
    }
}

/// The cards of a column, the one that changed last first.
pub fn lane<'a, K>(
    cards: &'a [Card<K>],
    bucket: Bucket,
    filters: &Filters,
    search: &str,
) -> Vec<&'a Card<K>> {
    let mut found: Vec<&Card<K>> = cards
        .iter()
        .filter(|card| card.bucket == bucket && filters.matches(card, search))
        .collect();
    found.sort_by_key(|card| std::cmp::Reverse(card.changed));
    found
}

/// How long `since` is past, at `now`, in its largest unit; `None` when it is not a minute.
pub const fn ago(since: u64, now: u64) -> Option<(u64, char)> {
    match now.saturating_sub(since) {
        0..60 => None,
        seconds @ 60..3600 => Some((seconds / 60, 'm')),
        seconds @ 3600..86400 => Some((seconds / 3600, 'h')),
        seconds => Some((seconds / 86400, 'd')),
    }
}

#[cfg(test)]
mod tests {
    use super::{Bucket, Card, Filters, Review, STALE_AFTER, ago, lane, toggle};
    use crate::status::Status;

    fn card(key: u8, workspace: &str, changed: u64) -> Card<u8> {
        Card {
            key,
            agent: "Claude Code".to_owned(),
            bucket: Bucket::Working,
            status: Status::Working,
            monitoring: false,
            conversation: None,
            task: Some("fix the parser".to_owned()),
            asked: None,
            answered: None,
            ask: None,
            project: "app".to_owned(),
            workspace: workspace.to_owned(),
            stage: Some("In progress".to_owned()),
            review: None,
            subagents: vec!["Explore".to_owned()],
            started: 0,
            finished: None,
            changed,
            unseen: false,
        }
    }

    #[test]
    fn a_quiet_agent_is_idle_and_one_that_asks_needs_you() {
        assert_eq!(Bucket::of(Status::Working, 0), Bucket::Working);
        assert_eq!(Bucket::of(Status::Working, STALE_AFTER), Bucket::Idle);
        assert_eq!(Bucket::of(Status::Waiting, STALE_AFTER), Bucket::Attention);
        assert_eq!(Bucket::of(Status::Done, 0), Bucket::Done);
        assert_eq!(Bucket::of(Status::Failed, 0), Bucket::Done);
        assert_eq!(Bucket::of(Status::Running, 0), Bucket::Idle);
    }

    #[test]
    fn cards_are_searched_filtered_and_sorted_by_their_last_change() {
        let mut cards = vec![card(1, "one", 5), card(2, "two", 9)];
        cards[1].review = Some((12, Review::Draft));
        let mut filters = Filters::default();
        let keys = |filters: &Filters, search: &str| {
            lane(&cards, Bucket::Working, filters, search)
                .into_iter()
                .map(|card| card.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&filters, ""), [2, 1]);
        assert_eq!(keys(&filters, " PARSER "), [2, 1]);
        assert_eq!(keys(&filters, "explore"), [2, 1]);
        assert_eq!(keys(&filters, "#12"), [2]);
        assert_eq!(keys(&filters, "one"), [1]);
        toggle(&mut filters.reviews, Review::None);
        assert_eq!(keys(&filters, ""), [1]);
        toggle(&mut filters.reviews, Review::Draft);
        assert_eq!(keys(&filters, ""), [2, 1]);
        toggle(&mut filters.stages, "Done".to_owned());
        assert_eq!(keys(&filters, ""), [] as [u8; 0]);
        assert_eq!(filters.count(), 3);
        toggle(&mut filters.stages, "Done".to_owned());
        assert_eq!(filters.count(), 2);
    }

    #[test]
    fn an_age_is_said_in_its_largest_unit() {
        assert_eq!(ago(100, 130), None);
        assert_eq!(ago(100, 100 + 90), Some((1, 'm')));
        assert_eq!(ago(100, 100 + 7200), Some((2, 'h')));
        assert_eq!(ago(100, 100 + 3 * 86400), Some((3, 'd')));
    }
}
