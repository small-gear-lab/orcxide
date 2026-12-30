//! What the user says about a workspace, which git does not know.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use crate::statuses::Status;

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

/// A terminal that showed the address of a linked review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Origin {
    /// Which terminal it was, as long as it lives.
    pub terminal: String,
    /// The SSH host it was on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// What its tab was called.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The conversation of the agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// The most terminals that are kept for one link, and the longest text of one.
const MOST_ORIGINS: usize = 128;
const LONGEST: usize = 512;

impl Origin {
    fn same(&self, other: &Self) -> bool {
        (&self.host, &self.terminal, &self.agent, &self.conversation)
            == (
                &other.host,
                &other.terminal,
                &other.agent,
                &other.conversation,
            )
    }
}

// Each is a fact of its own.
#[allow(clippy::struct_excessive_bools)]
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
    /// A run of an automation made it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_automation: bool,
    /// The issues and reviews it is about, the one it was made for first. `link` is what an older list said.
    #[serde(alias = "link", deserialize_with = "one_or_many")]
    pub links: Vec<Link>,
    pub naming: Naming,
    /// The workspace it is nested under, which may be of another repository.
    pub parent: Option<PathBuf>,
    /// The terminals that showed each link, by its address.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub seen: BTreeMap<String, Vec<Origin>>,
    /// The pull request that the user unlinked, which what a terminal shows does not link again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlinked_pull: Option<u64>,
}

impl Details {
    /// Keep the terminal that showed the link at `url`. The same one is kept once.
    pub fn saw(&mut self, url: &str, mut origin: Origin) {
        for text in [
            &mut origin.label,
            &mut origin.agent,
            &mut origin.conversation,
        ] {
            *text = text
                .take()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty() && text.len() <= LONGEST);
        }
        let origins = self.seen.entry(url.to_owned()).or_default();
        match origins.iter().position(|have| have.same(&origin)) {
            Some(at) => origins[at] = origin,
            None if origins.len() < MOST_ORIGINS => origins.push(origin),
            None => {}
        }
    }

    /// Drop what belongs to links that are gone, and what a link that is there again lifts.
    pub fn tidy(&mut self) {
        let links = &self.links;
        self.seen
            .retain(|url, _| links.iter().any(|link| &link.url == url));
        let linked = |number: u64| {
            let ending = format!("/pull/{number}");
            links
                .iter()
                .any(|link| link.source == LinkSource::Pull && link.url.ends_with(&ending))
        };
        if self.unlinked_pull.is_some_and(linked) {
            self.unlinked_pull = None;
        }
    }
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
    use super::{Details, Link, LinkSource, Origin};

    #[test]
    fn a_terminal_is_kept_once_and_goes_with_its_link() {
        let url = "https://github.com/o/r/pull/4";
        let origin = |terminal: &str, label: &str| Origin {
            terminal: terminal.to_owned(),
            label: Some(label.to_owned()),
            ..Origin::default()
        };
        let mut details = Details {
            links: vec![Link {
                source: LinkSource::Pull,
                key: "#4".to_owned(),
                url: url.to_owned(),
            }],
            unlinked_pull: Some(4),
            ..Details::default()
        };
        details.saw(url, origin("a", "one"));
        details.saw(url, origin("a", "two"));
        details.saw(url, origin("b", "  "));
        details.tidy();
        assert_eq!(details.seen[url][0], origin("a", "two"));
        assert_eq!(details.seen[url][1].label, None);
        assert_eq!(details.seen[url].len(), 2);
        // Linking it again lifts what unlinking it said.
        assert_eq!(details.unlinked_pull, None);
        details.links.clear();
        details.unlinked_pull = Some(4);
        details.tidy();
        assert!(details.seen.is_empty());
        assert_eq!(details.unlinked_pull, Some(4));
    }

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
