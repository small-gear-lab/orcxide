//! What the user says about a workspace, which git does not know.

use serde::{Deserialize, Serialize};

/// Where the work stands: Orca's default statuses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Status {
    Todo,
    #[default]
    InProgress,
    InReview,
    Done,
}

impl Status {
    pub const ALL: [Self; 4] = [Self::Todo, Self::InProgress, Self::InReview, Self::Done];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Todo => "Todo",
            Self::InProgress => "In progress",
            Self::InReview => "In review",
            Self::Done => "Done",
        }
    }
}

/// What a workspace was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkSource {
    /// An issue of the forge of the repository.
    Issue,
    /// A pull or merge request.
    Pull,
    Linear,
    Jira,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub source: LinkSource,
    /// `#12`, or as `ENG-12`.
    pub key: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    /// Shown instead of the branch.
    pub name: Option<String>,
    pub comment: Option<String>,
    pub status: Status,
    /// Listed before the others of its repository.
    pub pinned: bool,
    /// No notifications for what happens in it.
    pub muted: bool,
    /// It was made from the command line.
    pub from_cli: bool,
    pub link: Option<Link>,
    pub naming: Naming,
}

/// Where the name of a workspace comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Naming {
    /// It was given, or nothing is to change it.
    #[default]
    Kept,
    /// It was made without a name: the first request of an agent in it names it.
    FromFirstRequest,
}
