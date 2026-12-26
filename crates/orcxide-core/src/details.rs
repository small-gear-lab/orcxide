//! What the user says about a workspace, which git does not know.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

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
    /// The issues and reviews it is about, the one it was made for first. `link` is what an older list said.
    #[serde(alias = "link", deserialize_with = "one_or_many")]
    pub links: Vec<Link>,
    pub naming: Naming,
    /// The workspace it is nested under, which may be of another repository.
    pub parent: Option<PathBuf>,
}

/// The list of links, or the one link or nothing that was kept before there could be several.
fn one_or_many<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Link>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Kept {
        Many(Vec<Link>),
        One(Option<Link>),
    }
    Ok(match Kept::deserialize(from)? {
        Kept::Many(links) => links,
        Kept::One(link) => link.into_iter().collect(),
    })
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

#[cfg(test)]
mod tests {
    use super::Details;

    #[test]
    fn the_one_link_that_was_kept_before_is_read() {
        let link = r##"{"source":"Issue","key":"#1","url":"u"}"##;
        let read = |text: &str| {
            serde_json::from_str::<Details>(text)
                .expect("details")
                .links
        };
        assert_eq!(read(&format!(r#"{{"link":{link}}}"#)).len(), 1);
        assert_eq!(read(&format!(r#"{{"links":[{link},{link}]}}"#)).len(), 2);
        assert_eq!(read(r#"{"link":null}"#), Vec::new());
        assert_eq!(read("{}"), Vec::new());
    }
}
