//! Which issues and pull requests are listed, and which page of them.
//!
//! The states, the choices of whose they are and the way `gh` is asked for a page follow Orca
//! (<https://github.com/stablyai/orca>, commit 5958ef38fc61): src/shared/work-items/task-preset-query.ts,
//! src/shared/work-items/work-item-pagination.ts and src/main/github/client/list/work-item-list-request.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

/// How many of each kind a page of the window holds, as in Orca.
pub const PER_PAGE: usize = 36;
/// The most a search of GitHub gives.
const MOST: usize = 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kinds {
    #[default]
    All,
    Pulls,
    Issues,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Open,
    /// Closed without being merged.
    Closed,
    Merged,
    Any,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Whose {
    #[default]
    Anyone,
    Mine,
    AssignedToMe,
    /// Pull requests that wait for a review of the user.
    ReviewRequested,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub kinds: Kinds,
    pub state: State,
    pub whose: Whose,
    /// What is searched for, as the search of GitHub reads it.
    pub text: String,
    /// Counted from 0.
    pub page: usize,
    pub per_page: usize,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            kinds: Kinds::default(),
            state: State::default(),
            whose: Whose::default(),
            text: String::new(),
            page: 0,
            per_page: PER_PAGE,
        }
    }
}

impl Filter {
    /// Whether it lists what is listed when nothing is chosen.
    pub fn is_plain(&self) -> bool {
        (self.kinds, self.state, self.whose) == (Kinds::All, State::Open, Whose::Anyone)
            && self.text.trim().is_empty()
    }

    pub const fn pulls(&self) -> bool {
        !matches!(self.kinds, Kinds::Issues)
    }

    /// An issue is never merged, and nobody is asked to review one.
    pub const fn issues(&self) -> bool {
        !matches!(self.kinds, Kinds::Pulls)
            && !matches!(self.state, State::Merged)
            && !matches!(self.whose, Whose::ReviewRequested)
    }

    /// Where the page starts and ends among all that match.
    const fn bounds(&self) -> (usize, usize) {
        let start = self.page.saturating_mul(self.per_page);
        (start, start.saturating_add(self.per_page))
    }

    /// What is asked of `gh pr list` or `gh issue list`, with its fields.
    pub fn arguments(&self, pull: bool, fields: &str) -> Vec<String> {
        let kind = if pull { "pr" } else { "issue" };
        // One more than the page holds, to tell whether there is another.
        let limit = (self.bounds().1.min(MOST) + 1).to_string();
        let mut words = [kind, "list", "--limit", &limit, "--json", fields]
            .map(str::to_owned)
            .to_vec();
        if self.is_plain() {
            return words;
        }
        let mut search = Vec::new();
        match self.state {
            State::Open => search.push("is:open"),
            State::Closed => {
                search.push("is:closed");
                if pull {
                    search.push("-is:merged");
                }
            }
            State::Merged => search.push("is:merged"),
            State::Any => {}
        }
        match self.whose {
            Whose::Anyone => {}
            Whose::Mine => search.push("author:@me"),
            Whose::AssignedToMe => search.push("assignee:@me"),
            Whose::ReviewRequested => search.push("review-requested:@me"),
        }
        if !self.text.trim().is_empty() {
            search.push(self.text.trim());
        }
        search.push("sort:created-desc");
        words.extend(["--state".to_owned(), "all".to_owned()]);
        // Joined to its option, so that no text is taken for one.
        words.push(format!("--search={}", search.join(" ")));
        words
    }

    /// Cut what `gh` listed to the page, and say whether more follow.
    pub fn page_of<T>(&self, mut all: Vec<T>) -> (Vec<T>, bool) {
        let (start, end) = self.bounds();
        let more = all.len() > end && end < MOST;
        all.truncate(end);
        (all.split_off(start.min(all.len())), more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_is_told_to_gh_and_cut_into_pages() {
        let plain = Filter {
            per_page: 2,
            ..Filter::default()
        };
        assert_eq!(
            plain.arguments(true, "number"),
            ["pr", "list", "--limit", "3", "--json", "number"]
        );
        assert_eq!(plain.page_of(vec![1, 2, 3]), (vec![1, 2], true));
        let filter = Filter {
            state: State::Closed,
            whose: Whose::Mine,
            text: " --web label:bug ".to_owned(),
            page: 1,
            per_page: 2,
            ..Filter::default()
        };
        let asked = filter.arguments(true, "number");
        assert_eq!(asked[3], "5");
        assert_eq!(
            asked.last().map(String::as_str),
            Some("--search=is:closed -is:merged author:@me --web label:bug sort:created-desc")
        );
        assert!(
            !filter
                .arguments(false, "number")
                .join(" ")
                .contains("merged")
        );
        assert_eq!(filter.page_of(vec![1, 2, 3]), (vec![3], false));
        let merged = Filter {
            state: State::Merged,
            ..Filter::default()
        };
        assert!(merged.pulls() && !merged.issues());
    }
}
