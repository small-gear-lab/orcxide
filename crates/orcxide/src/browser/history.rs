//! The pages that were visited, and what the address bar suggests of them.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/shared/workspace-session/workspace-session-browser-history.ts`,
//! `src/renderer/src/store/slices/browser/history/browser-history-actions.ts`,
//! `src/renderer/src/lib/browser/history/browser-history-match.ts`,
//! `src/renderer/src/components/browser-pane/assemble-chrome/address-bar/browser-address-bar-suggestions.ts` and
//! `src/renderer/src/components/browser-pane/history/browser-history-view-rows.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::address::{SearchEngine, typed_address};
use crate::i18n::trf;

/// How many pages are kept.
pub const KEPT: usize = 1000;
/// How many rows the address bar suggests.
pub const SUGGESTED: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
    /// Milliseconds since 1970.
    pub last_visited_at: i64,
    pub count: u32,
}

/// A row under the address bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    /// The address, for a page that was visited; nothing for what is typed.
    pub subtitle: String,
    pub visited: bool,
}

/// What is taken away by "Clear history".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Since {
    All,
    /// Visits at or after this moment, in milliseconds since 1970.
    Moment(i64),
}

/// The visited pages, the last one first.
#[derive(Debug, Default)]
pub struct History {
    visits: Vec<Visit>,
    /// Where they are kept; nowhere without it.
    file: Option<PathBuf>,
}

/// Two addresses of one page are the same text here.
pub fn normalized(url: &str) -> String {
    let lowered = match url.split_once("://") {
        Some((scheme, rest)) => {
            let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let (host, path) = rest.split_at(at);
            format!(
                "{}://{}{path}",
                scheme.to_ascii_lowercase(),
                host.to_ascii_lowercase()
            )
        }
        None => url.to_owned(),
    };
    lowered
        .strip_suffix('/')
        .map_or_else(|| lowered.clone(), str::to_owned)
}

/// Whether a page is one to remember: not an empty one, nor what only the browser itself can show again.
fn remembered(url: &str) -> bool {
    let passing = ["about:", "data:", "blob:", "devtools:", "chrome:"];
    !url.is_empty()
        && !passing.iter().any(|scheme| url.starts_with(scheme))
        && !url.contains("/devtools/devtools_app.html?")
}

impl History {
    /// What is kept in `file`, which need not be there.
    pub fn read(file: Option<PathBuf>) -> Self {
        let mut visits: Vec<Visit> = file
            .as_deref()
            .and_then(|file| fs::read(file).ok())
            .and_then(|read| serde_json::from_slice(&read).ok())
            .unwrap_or_default();
        visits.sort_by_key(|visit| std::cmp::Reverse(visit.last_visited_at));
        visits.truncate(KEPT);
        Self { visits, file }
    }

    fn write(&self) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let said = |error: std::io::Error| format!("{}: {error}", file.display());
        fs::create_dir_all(file.parent().unwrap_or_else(|| Path::new("."))).map_err(said)?;
        let written = serde_json::to_vec(&self.visits).map_err(|error| error.to_string())?;
        // Never half a file: what was there stays until the new one is whole.
        let beside = file.with_extension("new");
        fs::write(&beside, written).map_err(said)?;
        fs::rename(&beside, file).map_err(said)
    }

    /// The page at `url` was gone to at `now`.
    pub fn visit(&mut self, url: &str, title: &str, now: i64) -> Result<(), String> {
        if !remembered(url) {
            return Ok(());
        }
        let same = normalized(url);
        let at = self.visits.iter().position(|v| normalized(&v.url) == same);
        let mut visit = at.map_or_else(
            || Visit {
                url: url.to_owned(),
                title: String::new(),
                last_visited_at: now,
                count: 0,
            },
            |at| self.visits.remove(at),
        );
        title.clone_into(&mut visit.title);
        visit.last_visited_at = now;
        visit.count = visit.count.saturating_add(1);
        self.visits.insert(0, visit);
        self.visits.truncate(KEPT);
        self.write()
    }

    /// A page that was visited says its title, as it does after it has loaded.
    pub fn retitle(&mut self, url: &str, title: &str) -> Result<(), String> {
        let same = normalized(url);
        let visit = self.visits.iter_mut().find(|v| normalized(&v.url) == same);
        match visit {
            Some(visit) if visit.title != title => {
                title.clone_into(&mut visit.title);
                self.write()
            }
            _ => Ok(()),
        }
    }

    /// Take in the pages of another browser, and say how many of them are kept now.
    pub fn merge(&mut self, imported: Vec<Visit>) -> Result<usize, String> {
        let mut known: HashMap<String, usize> = self
            .visits
            .iter()
            .enumerate()
            .map(|(at, visit)| (normalized(&visit.url), at))
            .collect();
        let mut touched = HashSet::new();
        for new in imported.into_iter().filter(|new| remembered(&new.url)) {
            let same = normalized(&new.url);
            if let Some(&at) = known.get(&same) {
                let old = &mut self.visits[at];
                let before = old.clone();
                old.last_visited_at = old.last_visited_at.max(new.last_visited_at);
                old.count = old.count.max(new.count);
                if old.title.trim().is_empty() {
                    old.title = new.title;
                }
                if *old != before {
                    touched.insert(same);
                }
            } else {
                known.insert(same.clone(), self.visits.len());
                touched.insert(same);
                self.visits.push(new);
            }
        }
        if touched.is_empty() {
            return Ok(0);
        }
        self.visits
            .sort_by_key(|visit| std::cmp::Reverse(visit.last_visited_at));
        self.visits.truncate(KEPT);
        let kept = self
            .visits
            .iter()
            .filter(|visit| touched.contains(&normalized(&visit.url)))
            .count();
        self.write()?;
        Ok(kept)
    }

    pub fn remove(&mut self, url: &str) -> Result<(), String> {
        let same = normalized(url);
        self.visits.retain(|v| normalized(&v.url) != same);
        self.write()
    }

    /// Take away the visits of `since`, and give them so that they can be put back.
    pub fn clear(&mut self, since: Since) -> (Vec<Visit>, Result<(), String>) {
        let removed = match since {
            Since::All => std::mem::take(&mut self.visits),
            Since::Moment(moment) => {
                let (kept, removed) = std::mem::take(&mut self.visits)
                    .into_iter()
                    .partition(|v| v.last_visited_at < moment);
                self.visits = kept;
                removed
            }
        };
        (removed, self.write())
    }

    /// Put back what was taken away. A page that has been visited again since keeps its newer row.
    pub fn restore(&mut self, removed: Vec<Visit>) -> Result<(), String> {
        let live: Vec<String> = self.visits.iter().map(|v| normalized(&v.url)).collect();
        self.visits.extend(
            removed
                .into_iter()
                .filter(|v| !live.contains(&normalized(&v.url))),
        );
        self.visits
            .sort_by_key(|v| std::cmp::Reverse(v.last_visited_at));
        self.write()
    }

    /// The pages that have every word of `sought` in their title or address, the last one first.
    pub fn rows(&self, sought: &str) -> Vec<&Visit> {
        let sought = sought.to_lowercase();
        let words: Vec<&str> = sought.split_whitespace().collect();
        self.visits
            .iter()
            .filter(|visit| {
                let text = format!("{}\n{}", visit.title, visit.url).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .collect()
    }

    /// The visits that fit what is typed, the best first. How well one fits comes before how often and how lately
    /// it was visited.
    fn matches(&self, typed: &str, now: i64) -> Vec<&Visit> {
        let sought = typed.to_lowercase();
        let with_www = sought.starts_with("www.");
        let mut found: Vec<(u8, i64, &Visit)> = self
            .visits
            .iter()
            .filter_map(|visit| {
                let url = visit.url.to_lowercase();
                let host = url
                    .split_once("://")
                    .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
                    .unwrap_or_default();
                // With `www.` typed the host is taken as it is, else without it.
                let host = if with_www {
                    host
                } else {
                    host.strip_prefix("www.").unwrap_or(host)
                };
                let tier = if (!host.is_empty() && host.starts_with(&sought))
                    || url.starts_with(&sought)
                {
                    0
                } else if host.contains(&sought) {
                    1
                } else if visit.title.to_lowercase().contains(&sought) {
                    2
                } else if url.contains(&sought) {
                    3
                } else {
                    return None;
                };
                Some((tier, score(visit, now), visit))
            })
            .collect();
        found.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(b.1.cmp(&a.1))
                .then(b.2.last_visited_at.cmp(&a.2.last_visited_at))
                .then(a.2.url.cmp(&b.2.url))
        });
        found.into_iter().map(|(_, _, visit)| visit).collect()
    }

    pub const fn is_empty(&self) -> bool {
        self.visits.is_empty()
    }

    /// The few pages that the list to jump with offers for `typed`: none for a single letter, a path or a search that
    /// is asked for with `?`, and none that has it only in what is asked of the page.
    pub fn pages(&self, typed: &str, now: i64) -> Vec<&Visit> {
        if typed.chars().count() < 2 || typed.len() > 2048 || typed.starts_with(['/', '~', '?']) {
            return Vec::new();
        }
        let sought = typed.to_lowercase();
        let found = self.matches(typed, now).into_iter().filter(|visit| {
            let page = visit.url.split(['?', '#']).next().unwrap_or_default();
            page.to_lowercase().contains(&sought) || visit.title.to_lowercase().contains(&sought)
        });
        found.take(3).collect()
    }

    /// The pages of the web that are visited most and most lately, without those of this machine: servers there are
    /// listed for what they serve now.
    pub fn top_sites(&self, limit: usize, now: i64) -> Vec<&Visit> {
        let elsewhere = |url: &str| {
            let Ok(url) = url::Url::parse(url) else {
                return false;
            };
            let host = url.host_str().unwrap_or_default().trim_end_matches('.');
            matches!(url.scheme(), "http" | "https")
                && !matches!(
                    host,
                    "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "[::]"
                )
                && !host.ends_with(".localhost")
        };
        let mut found: Vec<&Visit> = self.visits.iter().filter(|v| elsewhere(&v.url)).collect();
        found.sort_by(|a, b| {
            score(b, now)
                .cmp(&score(a, now))
                .then(b.last_visited_at.cmp(&a.last_visited_at))
                .then(a.url.cmp(&b.url))
        });
        found.truncate(limit);
        found
    }

    /// What the address bar is completed to while `typed` is typed into it: the host of a visited page that starts with
    /// it, or with a path typed, the visited page itself. As in Orca, one that was typed in full opens as typed.
    pub fn completion(&self, typed: &str, now: i64) -> Option<String> {
        if typed.is_empty() || typed.len() > 2048 || typed.contains(char::is_whitespace) {
            return None;
        }
        let meant = typed_address(typed, SearchEngine::default(), "");
        let searched = meant == SearchEngine::default().search(typed);
        let same = normalized(&meant);
        if !searched && self.visits.iter().any(|v| normalized(&v.url) == same) {
            return None;
        }
        let found = self.matches(typed, now).into_iter();
        found
            .map(|visit| completed(typed, &visit.url))
            .find_map(|c| c)
    }

    /// The rows under an address bar that holds `value`. The first is what Enter does with it: with `completion`, which
    /// the bar then shows, it goes there. A search is said to be one of `engine`.
    pub fn suggestions(
        &self,
        value: &str,
        completion: Option<&str>,
        now: i64,
        engine: SearchEngine,
        kagi_link: &str,
    ) -> Vec<Suggestion> {
        let visited = |visit: &Visit| Suggestion {
            url: visit.url.clone(),
            title: if visit.title.is_empty() {
                visit.url.clone()
            } else {
                visit.title.clone()
            },
            subtitle: visit.url.clone(),
            visited: true,
        };
        let typed = value.trim();
        if typed.is_empty() || typed == "about:blank" || typed.starts_with("data:") {
            return self.visits.iter().take(SUGGESTED).map(visited).collect();
        }
        let url = typed_address(typed, engine, kagi_link);
        let search = url == engine.search_with(typed, kagi_link);
        let same = normalized(&url);
        let mut found = self.matches(typed, now);
        let at = found.iter().position(|v| normalized(&v.url) == same);
        let mut first = at.map_or_else(
            || Suggestion {
                url,
                title: String::new(),
                subtitle: String::new(),
                visited: false,
            },
            |at| visited(found.remove(at)),
        );
        typed.clone_into(&mut first.title);
        first.subtitle = if search {
            trf("{} Search", &[engine.title()])
        } else {
            String::new()
        };
        let Some(completion) = completion else {
            return std::iter::once(first)
                .chain(found.into_iter().take(SUGGESTED - 1).map(visited))
                .collect();
        };
        let target = typed_address(completion, engine, kagi_link);
        let there = normalized(&target);
        let at = found.iter().position(|v| normalized(&v.url) == there);
        let row = Suggestion {
            visited: at.is_some(),
            url: at.map_or(target, |at| found.remove(at).url.clone()),
            title: completion.to_owned(),
            subtitle: String::new(),
        };
        // What was typed can still be opened as it is.
        let as_typed = (normalized(&first.url) != normalized(&row.url)).then_some(first);
        let others = SUGGESTED - 1 - usize::from(as_typed.is_some());
        std::iter::once(row)
            .chain(found.into_iter().take(others).map(visited))
            .chain(as_typed)
            .collect()
    }
}

/// `typed` completed toward the visited `url`.
fn completed(typed: &str, url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let scheme = typed.find("://").map_or(0, |at| at + 3);
    let path_start = typed[scheme..].find('/').map(|at| scheme + at);
    let web = matches!(parsed.scheme(), "http" | "https");
    // The host of a file is never a site to complete to.
    if path_start.is_none() && !web {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let bare = |text: &str| text.strip_prefix("www.").unwrap_or(text).to_owned();
    let forms = if path_start.is_none() {
        vec![
            bare(&host),
            host.clone(),
            format!("{}://{host}", parsed.scheme()),
        ]
    } else {
        let after = url.split_once("://").map_or(url, |(_, rest)| rest);
        vec![bare(after), after.to_owned(), url.to_owned()]
    };
    // Hosts are the same in either case; paths and queries are not.
    let prefix = path_start.unwrap_or(typed.len());
    let form = forms.into_iter().find(|form| {
        let head = form
            .get(..prefix)
            .zip(typed.get(..prefix))
            .is_some_and(|(form, typed)| form.eq_ignore_ascii_case(typed));
        head && form[prefix..].starts_with(&typed[prefix..])
    })?;
    let text = format!("{typed}{}", form.get(typed.len()..)?);
    if text.len() == typed.len() {
        return None;
    }
    // What the bar then holds has to go where the completion says: a single name is searched for, and another scheme
    // than that of the visit is another site.
    let engine = SearchEngine::default();
    let target = typed_address(&text, engine, "");
    let goes = target != engine.search(&text)
        && if path_start.is_none() {
            url::Url::parse(&target).is_ok_and(|t| t.scheme() == parsed.scheme())
        } else {
            normalized(&target) == normalized(url)
        };
    goes.then_some(text)
}

/// How often and how lately, in thousandths so that hours count in parts.
fn score(visit: &Visit, now: i64) -> i64 {
    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 24 * HOUR;
    let often = i64::from(visit.count.min(50));
    let age = (now - visit.last_visited_at).clamp(0, DAY);
    often * 1000 + (DAY - age) * 1000 / HOUR
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_few_pages_are_offered_and_none_for_what_is_only_asked_of_one() {
        let mut history = super::History::default();
        for url in [
            "https://docs.rs/serde",
            "https://docs.rs/tokio",
            "https://docs.rs/url",
            "https://docs.rs/jiff",
            "https://search.test/?q=crate",
        ] {
            history.visit(url, "", 1).expect("kept nowhere");
        }
        let pages = |typed: &str| history.pages(typed, 2).len();
        assert_eq!(pages("docs"), 3);
        assert_eq!(pages("serde"), 1);
        for none in ["d", "crate", "/docs", "?docs"] {
            assert_eq!(pages(none), 0, "{none}");
        }
    }

    use super::*;

    const HOUR: i64 = 3_600_000;

    fn history(visits: &[(&str, &str, i64)]) -> History {
        let mut history = History::default();
        for &(url, title, at) in visits {
            history.visit(url, title, at).expect("kept");
        }
        history
    }

    fn urls(rows: &[Suggestion]) -> Vec<&str> {
        rows.iter().map(|row| row.url.as_str()).collect()
    }

    #[test]
    fn the_sites_visited_most_are_offered_without_those_of_this_machine() {
        let history = history(&[
            ("https://a.example/", "A", 1),
            ("http://localhost:3000/", "Dev", 9),
            ("https://b.example/", "B", 2),
        ]);
        let urls: Vec<&str> = history
            .top_sites(8, 10)
            .iter()
            .map(|v| v.url.as_str())
            .collect();
        assert_eq!(urls, ["https://b.example/", "https://a.example/"]);
    }

    #[test]
    fn a_page_is_kept_once_and_empty_ones_are_not() {
        let history = history(&[
            ("http://A.test/x/", "one", 1),
            ("about:blank", "", 2),
            ("data:text/html,x", "", 3),
            ("http://b.test", "two", 4),
            ("HTTP://a.test/x", "three", 5),
        ]);
        let rows = history.rows("");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].title.as_str(), rows[0].count), ("three", 2));
        assert_eq!(rows[1].url, "http://b.test");
    }

    #[test]
    fn the_host_that_was_meant_comes_before_one_that_only_holds_the_text() {
        let history = history(&[
            ("https://www.docs.test/a", "Guide", HOUR),
            ("https://other.test/docs", "Else", 2 * HOUR),
            ("https://mydocs.test/", "Mine", 3 * HOUR),
            ("https://title.test/", "The docs", 4 * HOUR),
        ]);
        let rows = history.suggestions("docs", None, 5 * HOUR, SearchEngine::Google, "");
        assert_eq!(rows[0].subtitle, "Google Search");
        assert_eq!(
            urls(&rows),
            [
                "https://www.google.com/search?q=docs",
                "https://www.docs.test/a",
                "https://mydocs.test/",
                "https://title.test/",
                "https://other.test/docs",
            ]
        );
        assert!(!rows[0].visited && rows[1].visited);
    }

    #[test]
    fn what_is_typed_is_the_first_row_and_nothing_typed_lists_the_last_ones() {
        let visits: Vec<(String, i64)> = (0..12)
            .map(|n| (format!("http://localhost:{}/", 8000 + n), n * HOUR))
            .collect();
        let mut history = History::default();
        for (url, at) in &visits {
            history.visit(url, "", *at).expect("kept");
        }
        let rows =
            |typed: &str| history.suggestions(typed, None, 12 * HOUR, SearchEngine::Google, "");
        let recent = rows(" ");
        assert_eq!(recent.len(), SUGGESTED);
        assert_eq!(recent[0].url, "http://localhost:8011/");
        let typed = rows("localhost:8003");
        assert_eq!(urls(&typed), ["http://localhost:8003/"]);
        assert_eq!(typed[0].title, "localhost:8003");
        assert_eq!(rows("localhost").len(), SUGGESTED);
    }

    #[test]
    fn a_visited_host_completes_what_is_typed() {
        let history = history(&[
            ("https://www.docs.test/a/b", "Guide", HOUR),
            ("http://localhost:3000/x", "Dev", 2 * HOUR),
        ]);
        let completion = |typed: &str| history.completion(typed, 3 * HOUR);
        assert_eq!(completion("do").as_deref(), Some("docs.test"));
        assert_eq!(completion("DOCS.").as_deref(), Some("DOCS.test"));
        assert_eq!(completion("loc").as_deref(), Some("localhost:3000"));
        assert_eq!(
            completion("www.docs.test/a").as_deref(),
            Some("www.docs.test/a/b")
        );
        // Without `www.` it would be another address than the one that was visited.
        assert_eq!(completion("docs.test/a"), None);
        for none in ["", "docs test", "a", "x", "docs.test/A", "localhost:3000/x"] {
            assert_eq!(completion(none), None, "{none}");
        }
        let rows = history.suggestions("do", Some("docs.test"), 3 * HOUR, SearchEngine::Google, "");
        assert_eq!(
            urls(&rows),
            [
                "https://docs.test",
                "https://www.docs.test/a/b",
                "https://www.google.com/search?q=do"
            ]
        );
    }

    #[test]
    fn what_was_cleared_can_be_put_back_beside_newer_visits() {
        let mut history = History::default();
        history.visit("http://a.test", "a", 10).expect("kept");
        history.visit("http://b.test", "b", 20).expect("kept");
        let (removed, _) = history.clear(Since::All);
        history.visit("http://a.test", "again", 30).expect("kept");
        history.restore(removed).expect("restored");
        let titles: Vec<&str> = history.rows("").iter().map(|v| v.title.as_str()).collect();
        assert_eq!(titles, ["again", "b"]);
    }

    #[test]
    fn visits_are_kept_in_their_file_until_removed_or_cleared() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-browser-history-{}", std::process::id()));
        let file = directory.join("history.json");
        let mut history = History::read(Some(file.clone()));
        history.visit("http://a.test", "a", 10).expect("kept");
        history.visit("http://b.test", "b", 20).expect("kept");
        history.visit("http://c.test", "c", 30).expect("kept");
        history.retitle("http://a.test", "A").expect("kept");
        history.remove("http://b.test/").expect("removed");
        let read = History::read(Some(file.clone()));
        let titles: Vec<&str> = read.rows("").iter().map(|v| v.title.as_str()).collect();
        assert_eq!(titles, ["c", "A"]);
        assert_eq!(read.rows("A.TEST a").len(), 1);
        let mut read = read;
        read.clear(Since::Moment(30)).1.expect("cleared");
        assert_eq!(History::read(Some(file.clone())).rows("").len(), 1);
        read.clear(Since::All).1.expect("cleared");
        assert_eq!(History::read(Some(file)).rows("").len(), 0);
        fs::remove_dir_all(&directory).expect("remove");
    }
}
