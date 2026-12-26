// What the links of an item lead to follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/bots/items/bot-item-close-guard.ts (the state of a pull request, what counts as open work)
//   src/shared/bots/items/bot-item-open-work.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pull requests, issues and waits that the items of a bot link, read with the `gh` of the user.

use orcxide_core::{link_issue, link_pull};

use crate::automations::Store;
use crate::github::Gh;
use crate::github::items::Checks;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl PullState {
    /// As it is written in what is told of it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    pub const fn open(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}

/// What GitHub says of a pull request or an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    Pull {
        state: PullState,
        checks: Checks,
        title: String,
    },
    Issue {
        open: bool,
        title: String,
    },
}

/// Read what a link leads to on GitHub; `None` for other links, and when it cannot be read.
pub fn read(gh: &Gh, link: &str) -> Option<Fact> {
    let (kind, (repo, number), fields) = if let Some(pull) = link_pull(link) {
        ("pr", pull, "state,isDraft,title,statusCheckRollup")
    } else {
        ("issue", link_issue(link)?, "state,title")
    };
    let number = number.to_string();
    let view = gh
        .json(&[kind, "view", &number, "--repo", repo, "--json", fields])
        .ok()?;
    let title = view["title"].as_str().unwrap_or_default().to_owned();
    let state = view["state"].as_str()?;
    if kind == "issue" {
        let open = state.eq_ignore_ascii_case("open");
        return Some(Fact::Issue { open, title });
    }
    let state = match state {
        "MERGED" => PullState::Merged,
        "CLOSED" => PullState::Closed,
        _ if view["isDraft"] == true => PullState::Draft,
        _ => PullState::Open,
    };
    let checks = Checks::of(&view["statusCheckRollup"]);
    Some(Fact::Pull {
        state,
        checks,
        title,
    })
}

/// The pull requests among `links` that are still open, each as a line that names it.
pub fn open_pulls(gh: &Gh, links: &[String]) -> Vec<String> {
    let pulls = links.iter().filter_map(|link| {
        let (repo, number) = link_pull(link)?;
        let Some(Fact::Pull { state, .. }) = read(gh, link) else {
            return None;
        };
        state.open().then(|| {
            format!(
                "{repo}#{number} ({}) https://github.com/{repo}/pull/{number}",
                state.name()
            )
        })
    });
    pulls.collect()
}

/// The automations among `links` that will still wake the bot.
pub fn active_waits(store: &Store, links: &[String]) -> Vec<String> {
    let automations = store.automations().unwrap_or_default();
    let named = links.iter().filter_map(|l| l.strip_prefix("automation:"));
    let active = named.filter(|name| automations.iter().any(|a| a.name == *name && !a.paused));
    active.map(|name| format!("automation:{name}")).collect()
}
