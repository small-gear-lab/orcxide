//! The figures of a range and a scope.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028):
//! `src/main/claude-usage/{claude-usage-report-aggregation,claude-usage-session-rows,worktree-attribution}.ts`,
//! `src/main/usage/rollups`, `src/main/usage/reporting/range-query` and
//! `src/main/usage/worktree-attribution/usage-path-comparison.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use jiff::civil::Date;
use jiff::tz::TimeZone;

use super::{Event, Log, Source, Tokens, pricing};

/// How far back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Range {
    Week,
    #[default]
    Month,
    Quarter,
    All,
}

/// Which directories count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Only what ran in a worktree that is known here.
    #[default]
    Worktrees,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct Query {
    pub range: Range,
    pub scope: Scope,
    pub worktrees: Vec<Worktree>,
    pub today: Date,
    pub zone: TimeZone,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub sessions: usize,
    /// Answers of a model: the turns of Claude, the events of Codex.
    pub turns: usize,
    pub turns_without_cache_read: usize,
    pub tokens: Tokens,
    pub cost: Option<f64>,
    /// Some model has no price, so that its tokens are not in `cost`.
    pub unpriced: bool,
    pub top_model: Option<String>,
    pub top_project: Option<String>,
}

/// One model or one project.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Empty for a model that the transcript does not name.
    pub label: String,
    pub sessions: usize,
    pub turns: usize,
    pub tokens: Tokens,
    /// Of a model only, as in Orca.
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub session: String,
    /// Seconds since 1970.
    pub last_active: i64,
    pub minutes: i64,
    /// Empty when the session ran in several places.
    pub project: String,
    pub branch: Option<String>,
    /// The last model of Claude; of Codex nothing when there were several.
    pub model: Option<String>,
    pub mixed_models: bool,
    pub turns: usize,
    pub tokens: Tokens,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub summary: Summary,
    pub days: Vec<(Date, Tokens)>,
    pub models: Vec<Row>,
    pub projects: Vec<Row>,
    /// The latest twelve.
    pub sessions: Vec<SessionRow>,
}

/// Where an answer was given: the worktree that holds the directory, or the directory itself.
#[derive(Debug, Clone)]
struct Place {
    key: String,
    label: String,
    ours: bool,
}

fn place(cwd: Option<&str>, worktrees: &[(PathBuf, &str)]) -> Place {
    let Some(cwd) = cwd else {
        return Place {
            key: "unscoped".to_owned(),
            label: "Unknown location".to_owned(),
            ours: false,
        };
    };
    let real = std::fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let holder = worktrees
        .iter()
        .filter(|(path, _)| real.starts_with(path))
        .max_by_key(|(path, _)| path.as_os_str().len());
    if let Some((path, name)) = holder {
        return Place {
            key: format!("worktree:{}", path.display()),
            label: (*name).to_owned(),
            ours: true,
        };
    }
    let names: Vec<_> = Path::new(cwd)
        .iter()
        .map(|p| p.to_string_lossy())
        .filter(|p| p != "/")
        .collect();
    let last = names[names.len().saturating_sub(2)..].join("/");
    Place {
        key: format!("cwd:{cwd}"),
        label: if last.is_empty() {
            cwd.to_owned()
        } else {
            last
        },
        ours: false,
    }
}

#[derive(Default)]
struct Group<'a> {
    row_turns: usize,
    tokens: Tokens,
    cost: Option<f64>,
    label: String,
    sessions: BTreeSet<&'a str>,
}

impl<'a> Group<'a> {
    fn add(&mut self, event: &'a Event, cost: Option<f64>) {
        self.row_turns += 1;
        self.tokens.add(&event.tokens);
        if let Some(cost) = cost {
            *self.cost.get_or_insert(0.0) += cost;
        }
    }
}

fn rows(groups: BTreeMap<String, Group<'_>>, priced: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = groups
        .into_values()
        .map(|g| Row {
            label: g.label,
            sessions: g.sessions.len(),
            turns: g.row_turns,
            tokens: g.tokens,
            cost: g.cost.filter(|_| priced),
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.tokens.total));
    rows
}

/// The events of a session, oldest first, with their places.
type Session<'a> = Vec<(&'a Event, &'a Place)>;

fn session_row(source: Source, id: &str, events: &Session<'_>, scope: Scope) -> Option<SessionRow> {
    let (first, last) = (events.first()?.0, events.last()?.0);
    let mut shown: Vec<_> = events
        .iter()
        .filter(|(_, p)| scope == Scope::All || p.ours)
        .collect();
    if shown.is_empty() {
        shown = events.iter().collect();
    }
    let places: BTreeSet<&str> = shown.iter().map(|(_, p)| p.key.as_str()).collect();
    let models: BTreeSet<&str> = shown
        .iter()
        .filter_map(|(e, _)| e.model.as_deref())
        .collect();
    let mixed = source != Source::Claude && models.len() > 1;
    let latest = events.iter().rev().find_map(|(e, _)| e.model.clone());
    let mut tokens = Tokens::default();
    for (event, _) in &shown {
        tokens.add(&event.tokens);
    }
    Some(SessionRow {
        session: id.to_owned(),
        last_active: last.at,
        minutes: (last.at - first.at + 30) / 60,
        project: match shown.first() {
            Some((_, p)) if places.len() == 1 => p.label.clone(),
            _ => String::new(),
        },
        branch: events.iter().rev().find_map(|(e, _)| e.branch.clone()),
        model: latest.filter(|_| !mixed),
        mixed_models: mixed,
        turns: shown.len(),
        tokens,
    })
}

/// A session counts once for each model and project it touched; for Claude under its last model only.
fn count_sessions<'a>(
    source: Source,
    scope: Scope,
    sessions: &BTreeMap<&'a str, Session<'_>>,
    models: &mut BTreeMap<String, Group<'a>>,
    projects: &mut BTreeMap<String, Group<'a>>,
) {
    for (id, events) in sessions {
        let latest = events.iter().rev().find_map(|(e, _)| e.model.as_deref());
        for (event, place) in events {
            if scope == Scope::Worktrees && !place.ours {
                continue;
            }
            let model = match source {
                Source::Claude => latest,
                Source::Codex | Source::OpenCode | Source::Muse => event.model.as_deref(),
            };
            if let Some(row) = models.get_mut(model.unwrap_or_default()) {
                row.sessions.insert(id);
            }
            if let Some(row) = projects.get_mut(&place.key) {
                row.sessions.insert(id);
            }
        }
    }
}

impl Log {
    #[must_use]
    pub fn report(&self, source: Source, query: &Query) -> Report {
        let mut events = self.events(source);
        events.sort_by_key(|e| e.at);
        let worktrees: Vec<_> = query
            .worktrees
            .iter()
            .map(|w| {
                let path = std::fs::canonicalize(&w.path).unwrap_or_else(|_| w.path.clone());
                (path, w.name.as_str())
            })
            .collect();
        let mut places = BTreeMap::new();
        for event in &events {
            places
                .entry(event.cwd.as_deref())
                .or_insert_with(|| place(event.cwd.as_deref(), &worktrees));
        }
        let day = |at: i64| {
            let stamp = jiff::Timestamp::from_second(at).unwrap_or_default();
            query.zone.to_datetime(stamp).date()
        };
        let cutoff = match query.range {
            Range::Week => Some(6),
            Range::Month => Some(29),
            Range::Quarter => Some(89),
            Range::All => None,
        }
        .map(|back| query.today.saturating_sub(jiff::Span::new().days(back)));
        let in_range = |date: Date| cutoff.is_none_or(|cutoff| date >= cutoff);

        let mut sessions = BTreeMap::<&str, Session<'_>>::new();
        for event in &events {
            let place = &places[&event.cwd.as_deref()];
            sessions
                .entry(&event.session)
                .or_default()
                .push((event, place));
        }
        sessions.retain(|_, events| {
            events.last().is_some_and(|(e, _)| in_range(day(e.at)))
                && (query.scope == Scope::All || events.iter().any(|(_, p)| p.ours))
        });

        let mut summary = Summary::default();
        let mut days = BTreeMap::<Date, Tokens>::new();
        let mut models = BTreeMap::<String, Group<'_>>::new();
        let mut projects = BTreeMap::<String, Group<'_>>::new();
        for event in &events {
            let place = &places[&event.cwd.as_deref()];
            let date = day(event.at);
            if !in_range(date) || (query.scope == Scope::Worktrees && !place.ours) {
                continue;
            }
            let cost = event.cost.or_else(|| {
                pricing::cost(source, event.model.as_deref(), &event.tokens, event.fast)
            });
            summary.turns += 1;
            summary.turns_without_cache_read += usize::from(event.tokens.cache_read == 0);
            summary.tokens.add(&event.tokens);
            summary.unpriced |= cost.is_none() && event.model.is_some();
            if let Some(cost) = cost {
                *summary.cost.get_or_insert(0.0) += cost;
            }
            days.entry(date).or_default().add(&event.tokens);
            let name = event.model.clone().unwrap_or_default();
            let model = models.entry(name.clone()).or_default();
            model.label = name;
            model.add(event, cost);
            let project = projects.entry(place.key.clone()).or_default();
            project.label.clone_from(&place.label);
            project.add(event, cost);
        }
        count_sessions(source, query.scope, &sessions, &mut models, &mut projects);
        summary.sessions = sessions.len();
        let models = rows(models, true);
        let projects = rows(projects, false);
        summary.top_model = models.first().map(|r| r.label.clone());
        summary.top_project = projects.first().map(|r| r.label.clone());
        let mut latest: Vec<_> = sessions
            .iter()
            .filter_map(|(id, events)| session_row(source, id, events, query.scope))
            .collect();
        latest.sort_by_key(|s| std::cmp::Reverse(s.last_active));
        latest.truncate(12);
        Report {
            summary,
            days: days.into_iter().collect(),
            models,
            projects,
            sessions: latest,
        }
    }
}
