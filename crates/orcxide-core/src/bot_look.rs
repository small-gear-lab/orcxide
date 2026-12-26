// Look around follows Orca (https://github.com/stablyai/orca), commit 51bdb5677:
//   src/shared/bots/look-around/bot-look-around.ts
//   src/main/bots/look-around/bot-look-around-schedule.ts
//   src/main/bots/look-around/bot-look-around-state.ts
//   src/main/bots/look-around/bot-look-around-prompt.ts
//   src/main/bots/look-around/bot-look-around-failures.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Look around: a bot reads what it can a few times a day and lists next steps for its owner, who starts or
//! dismisses each. This is the setting, when a look is due, what it found and what it is asked.

use std::fs;
use std::io;
use std::path::PathBuf;

use jiff::civil::Weekday;
use jiff::{Span, Timestamp, ZonedDateTime};
use serde::{Deserialize, Serialize};

use crate::redaction::redact_secrets;

pub const LOOK_FOCUS_MAX: usize = 500;
pub const SUGGESTION_TITLE_MAX: usize = 80;
pub const SUGGESTION_WHY_MAX: usize = 400;
pub const SUGGESTION_ASK_MAX: usize = 2000;
/// Suggestions of one look.
pub const SUGGESTIONS_PER_LOOK: usize = 5;
/// Suggestions shown before "Show N more".
pub const SUGGESTIONS_SHOWN: usize = 3;
/// Failed looks in a row after which Look around turns itself off.
pub const LOOK_FAILURES_TO_TURN_OFF: u32 = 10;

const DAY: i64 = 24 * 3600;
const DISMISSED_FOR: i64 = 30 * DAY;
const OPEN_FOR: i64 = 3 * DAY;
const STARTED_FOR: i64 = 14 * DAY;
const MOST_SUGGESTIONS: usize = 200;
const MOST_RUNS: usize = 50;
/// A look started this soon before an hour of the schedule stands in for it.
const RECENT: i64 = 3600;
/// Each bot starts up to this many minutes after the hour.
const SPREAD_MINUTES: u64 = 20;

/// How often a bot looks around; nothing runs at night.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LookEvery {
    #[default]
    #[serde(rename = "every-4h")]
    FourHours,
    #[serde(rename = "every-2h")]
    TwoHours,
    TwiceDaily,
    Mornings,
}

impl LookEvery {
    pub const ALL: [Self; 4] = [
        Self::FourHours,
        Self::TwoHours,
        Self::TwiceDaily,
        Self::Mornings,
    ];

    /// The local hours it looks at.
    #[must_use]
    pub const fn hours(self) -> &'static [i8] {
        match self {
            Self::FourHours => &[8, 12, 16, 20],
            Self::TwoHours => &[8, 10, 12, 14, 16, 18, 20],
            Self::TwiceDaily => &[8, 13],
            Self::Mornings => &[8],
        }
    }

    /// The word the command line takes.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::FourHours => "every-4h",
            Self::TwoHours => "every-2h",
            Self::TwiceDaily => "twice-daily",
            Self::Mornings => "mornings",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FourHours => "Every 4 hours, 8 AM to 8 PM",
            Self::TwoHours => "Every 2 hours, 8 AM to 8 PM",
            Self::TwiceDaily => "Twice a day, 8 AM and 1 PM",
            Self::Mornings => "Each morning at 8 AM",
        }
    }

    /// The seconds from one look to the next of a day, a day when it looks once.
    fn interval(self) -> i64 {
        match self.hours() {
            [first, second, ..] => i64::from(second - first) * 3600,
            _ => DAY,
        }
    }
}

/// The setting of one bot; on with the defaults unless it was said otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookSetting {
    pub on: bool,
    pub every: LookEvery,
    pub weekdays_only: bool,
    /// What to look for, in the owner's words; empty means anything waiting on them.
    pub focus: String,
    /// When it was last turned on; an hour before it is never caught up.
    pub since: Option<i64>,
}

impl Default for LookSetting {
    fn default() -> Self {
        Self {
            on: true,
            every: LookEvery::default(),
            weekdays_only: true,
            focus: String::new(),
            since: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LookRun {
    pub id: String,
    pub started: i64,
    pub ended: Option<i64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SuggestionStatus {
    #[default]
    Open,
    Started,
    Dismissed,
    Replaced,
}

/// One next step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Suggestion {
    pub id: u64,
    pub title: String,
    pub why: String,
    /// The message Start puts in the message box of the bot.
    pub ask: String,
    pub link: Option<String>,
    pub at: i64,
    pub run: String,
    pub status: SuggestionStatus,
    /// When it stopped being open.
    pub resolved: Option<i64>,
}

/// A suggestion as a run gives it.
#[derive(Debug, Clone, Default)]
pub struct NewSuggestion {
    pub title: String,
    pub why: String,
    pub ask: String,
    pub link: Option<String>,
}

/// The setting and the looks of one bot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub setting: LookSetting,
    /// When the bot had its first conversation; looks start one interval after it.
    pub armed: Option<i64>,
    pub runs: Vec<LookRun>,
    pub suggestions: Vec<Suggestion>,
    next_id: u64,
    /// The failed looks since the last one that did not fail.
    pub failures: u32,
    /// It turned itself off after that many failed looks.
    pub turned_off: bool,
}

/// The thing a link names: without query or fragment, and no tail past a number of a pull request or an issue.
fn normalized(link: &str) -> Option<String> {
    let rest = link.split_once("://")?.1;
    let rest = rest.split(['?', '#']).next()?;
    let mut parts = rest.split('/').filter(|part| !part.is_empty());
    let host = parts.next()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    let parts: Vec<String> = parts.map(str::to_lowercase).collect();
    let number = |at: usize| {
        let part = parts.get(at);
        part.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let github = parts.iter().position(|p| p == "pull" || p == "issues");
    let linear = parts.iter().position(|p| p == "issue");
    let kept = match (github, linear) {
        (Some(at), _) if number(at + 1) => at + 2,
        (_, Some(at)) if parts.len() > at + 1 => at + 2,
        _ => parts.len(),
    };
    Some(format!("{host}/{}", parts[..kept].join("/")))
}

fn title_key(title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// What makes two suggestions the same: the thing their link names, else their title.
fn key(title: &str, link: Option<&str>) -> String {
    link.and_then(normalized).map_or_else(
        || format!("title:{}", title_key(title)),
        |link| format!("link:{link}"),
    )
}

/// A link that names a credential in its text, or in a query or fragment parameter.
fn carries_credential(link: &str) -> bool {
    const NAMES: [&str; 11] = [
        "token",
        "secret",
        "passw",
        "apikey",
        "api_key",
        "api-key",
        "accesskey",
        "access_key",
        "signature",
        "credential",
        "session",
    ];
    if redact_secrets(link) != link {
        return true;
    }
    let Some((_, rest)) = link.split_once("://") else {
        return true;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.contains('@') {
        return true;
    }
    let after = rest.find(['?', '#']).map_or("", |at| &rest[at + 1..]);
    after.split(['&', '#', '?']).any(|pair| {
        let name = pair.split('=').next().unwrap_or_default().to_lowercase();
        name == "sig" || name.contains("auth") || NAMES.iter().any(|n| name.contains(n))
    })
}

/// A short name for the link of a suggestion: `repo#12` or `repo` for GitHub, else the host.
#[must_use]
pub fn suggestion_link_label(link: &str) -> String {
    let Some((_, rest)) = link.split_once("://") else {
        return link.to_owned();
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = rest.split('/').filter(|part| !part.is_empty());
    let host = parts.next().unwrap_or_default();
    let host = host.strip_prefix("www.").unwrap_or(host);
    let parts: Vec<&str> = parts.collect();
    if host == "github.com" {
        match parts[..] {
            [_, repo, "pull" | "issues", number, ..] => return format!("{repo}#{number}"),
            [_, repo, ..] => return repo.to_owned(),
            _ => {}
        }
    }
    host.to_owned()
}

/// How long after each hour the look of the bot starts, the same every time.
fn spread(folder: &str) -> i64 {
    let hash = folder
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    i64::try_from(hash % SPREAD_MINUTES).unwrap_or(0) * 60
}

/// The hours of the schedule on the day of `day`, as seconds.
fn slots(day: &ZonedDateTime, setting: &LookSetting) -> Vec<i64> {
    let weekend = matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
    if setting.weekdays_only && weekend {
        return Vec::new();
    }
    let hours = setting.every.hours().iter();
    hours
        .filter_map(|&hour| {
            let start = day.with().hour(hour).minute(0).second(0);
            let start = start.subsec_nanosecond(0).build().ok()?;
            Some(start.timestamp().as_second())
        })
        .collect()
}

impl Look {
    fn last_started(&self) -> i64 {
        self.runs.iter().map(|run| run.started).max().unwrap_or(0)
    }

    /// The hour that is due now: today's latest, one interval or more after the first conversation, unless it was
    /// looked at or a look started shortly before it.
    #[must_use]
    pub fn due(&self, now: &ZonedDateTime, folder: &str) -> Option<i64> {
        let armed = self.armed.filter(|_| self.setting.on)?;
        let spread = spread(folder);
        let second = now.timestamp().as_second();
        let slot = slots(now, &self.setting)
            .into_iter()
            .rfind(|slot| slot + spread <= second)?;
        let first = armed + self.setting.every.interval();
        let since = self.setting.since.unwrap_or(0);
        (slot >= first && slot + spread >= since && slot - self.last_started() >= RECENT)
            .then_some(slot)
    }

    /// When the next look starts; nothing before the first conversation.
    #[must_use]
    pub fn next_at(&self, now: &ZonedDateTime, folder: &str) -> Option<i64> {
        let armed = self.armed.filter(|_| self.setting.on)?;
        let spread = spread(folder);
        let second = now.timestamp().as_second();
        let first = armed + self.setting.every.interval();
        let last = self.last_started();
        (0..9).find_map(|days| {
            let day = now.checked_add(Span::new().days(days)).ok()?;
            slots(&day, &self.setting)
                .into_iter()
                .find(|&slot| slot >= first && slot - last >= RECENT && slot + spread > second)
                .map(|slot| slot + spread)
        })
    }

    /// Change the setting; turning it on stamps when.
    pub fn set(&mut self, change: impl FnOnce(&mut LookSetting), now: i64) {
        let was = self.setting.on;
        change(&mut self.setting);
        if self.setting.on && !was {
            self.setting.since = Some(now);
            self.failures = 0;
            self.turned_off = false;
        }
        if let Some((at, _)) = self.setting.focus.char_indices().nth(LOOK_FOCUS_MAX) {
            self.setting.focus.truncate(at);
        }
    }

    /// Drop what has had its time.
    fn expire(&mut self, now: i64) {
        for suggestion in &mut self.suggestions {
            if suggestion.status == SuggestionStatus::Open && now - suggestion.at > OPEN_FOR {
                suggestion.status = SuggestionStatus::Replaced;
                suggestion.resolved = Some(now);
            }
        }
        self.suggestions.retain(|s| {
            s.status == SuggestionStatus::Open || now - s.resolved.unwrap_or(s.at) <= DISMISSED_FOR
        });
        let excess = self.suggestions.len().saturating_sub(MOST_SUGGESTIONS);
        let mut left = excess;
        self.suggestions.retain(|s| {
            let drop = left > 0 && s.status == SuggestionStatus::Replaced;
            left -= usize::from(drop);
            !drop
        });
    }

    /// Begin a look and give its id.
    pub fn begin(&mut self, now: i64) -> String {
        let id = format!("look_{now}_{}", self.next_id);
        self.next_id += 1;
        self.runs.push(LookRun {
            id: id.clone(),
            started: now,
            ..LookRun::default()
        });
        let excess = self.runs.len().saturating_sub(MOST_RUNS);
        self.runs.drain(..excess);
        id
    }

    /// End a look. One that finished replaces the open list with what it found; one that failed only adds.
    pub fn end(&mut self, id: &str, now: i64, error: Option<&str>) {
        let Some(run) = self
            .runs
            .iter_mut()
            .find(|run| run.id == id && run.ended.is_none())
        else {
            return;
        };
        run.ended = Some(now);
        run.error = error.map(str::to_owned);
        if error.is_some() {
            self.failures += 1;
            if self.failures >= LOOK_FAILURES_TO_TURN_OFF {
                self.setting.on = false;
                self.turned_off = true;
            }
        } else {
            self.failures = 0;
            for suggestion in &mut self.suggestions {
                if suggestion.status == SuggestionStatus::Open && suggestion.run != id {
                    suggestion.status = SuggestionStatus::Replaced;
                    suggestion.resolved = Some(now);
                }
            }
        }
        self.expire(now);
    }

    /// Take what the look `run` suggests.
    ///
    /// # Errors
    ///
    /// Why it is not taken, in words for the agent.
    pub fn suggest(&mut self, run: &str, new: NewSuggestion, now: i64) -> Result<u64, String> {
        if !self.runs.iter().any(|r| r.id == run && r.ended.is_none()) {
            return Err("Only a look-around run can suggest next steps.".to_owned());
        }
        let text = |name: &str, value: &str, most: usize| {
            let long = value.trim().chars().count();
            if long == 0 || long > most {
                return Err(format!("--{name}: 1 to {most} characters"));
            }
            Ok(())
        };
        text("title", &new.title, SUGGESTION_TITLE_MAX)?;
        text("why", &new.why, SUGGESTION_WHY_MAX)?;
        text("ask", &new.ask, SUGGESTION_ASK_MAX)?;
        let link = new.link.as_deref();
        if link.is_some_and(|l| !(l.starts_with("https://") || l.starts_with("http://"))) {
            return Err("--link: an http or https address".to_owned());
        }
        let wanted = key(&new.title, link);
        let title = title_key(&new.title);
        let same = |s: &Suggestion| {
            key(&s.title, s.link.as_deref()) == wanted || title_key(&s.title) == title
        };
        let of_run = self.suggestions.iter().filter(|s| s.run == run);
        if of_run.clone().any(same) {
            return Err("Already suggested in this run.".to_owned());
        }
        if of_run.count() >= SUGGESTIONS_PER_LOOK {
            return Err(format!(
                "You already suggested {SUGGESTIONS_PER_LOOK} this time. Stop here."
            ));
        }
        let recently = |status: SuggestionStatus, within: i64| {
            self.suggestions.iter().any(|s| {
                s.status == status && same(s) && now - s.resolved.unwrap_or(s.at) <= within
            })
        };
        if recently(SuggestionStatus::Dismissed, DISMISSED_FOR) {
            return Err(
                "They dismissed this recently. Don’t suggest it again, in any wording.".to_owned(),
            );
        }
        if recently(SuggestionStatus::Started, STARTED_FOR) {
            return Err(
                "They already started this recently. Don’t suggest it again, in any wording."
                    .to_owned(),
            );
        }
        let said = format!("{}\n{}\n{}", new.title, new.why, new.ask);
        if redact_secrets(&said) != said || link.is_some_and(carries_credential) {
            return Err(
                "The request looks like it contains a credential. Leave secrets out of suggestions."
                    .to_owned(),
            );
        }
        self.expire(now);
        // Suggested again: it keeps its id and age, so it neither moves nor reads as new.
        let earlier = self.suggestions.iter().position(|s| {
            s.status == SuggestionStatus::Open && key(&s.title, s.link.as_deref()) == wanted
        });
        let (id, at) = earlier.map_or_else(
            || {
                self.next_id += 1;
                (self.next_id, now)
            },
            |at| (self.suggestions[at].id, self.suggestions[at].at),
        );
        let suggestion = Suggestion {
            id,
            title: new.title,
            why: new.why,
            ask: new.ask,
            link: new.link,
            at,
            run: run.to_owned(),
            status: SuggestionStatus::Open,
            resolved: None,
        };
        match earlier {
            Some(at) => self.suggestions[at] = suggestion,
            None => self.suggestions.push(suggestion),
        }
        Ok(id)
    }

    /// The owner starts or dismisses the suggestion.
    ///
    /// # Errors
    ///
    /// When it is no longer listed.
    pub fn resolve(&mut self, id: u64, to: SuggestionStatus, now: i64) -> Result<String, String> {
        let found = self
            .suggestions
            .iter_mut()
            .find(|s| s.id == id && s.status == SuggestionStatus::Open);
        let found = found.ok_or_else(|| "That suggestion is no longer listed.".to_owned())?;
        found.status = to;
        found.resolved = Some(now);
        Ok(found.ask.clone())
    }

    /// The suggestions listed now, the oldest first.
    #[must_use]
    pub fn open(&self, now: i64) -> Vec<&Suggestion> {
        let open = |s: &&Suggestion| s.status == SuggestionStatus::Open && now - s.at <= OPEN_FOR;
        self.suggestions.iter().filter(open).collect()
    }

    /// What a look is asked.
    #[must_use]
    pub fn prompt(&self, now: i64) -> String {
        const DEFAULT_FOCUS: &str = "Anything waiting on your owner: reviews asked of them, failing checks on \
                                     their work, questions put to them, follow-ups they promised.";
        let history = |heading: &str, status: SuggestionStatus, within: i64| -> Vec<String> {
            let lines: Vec<String> = self
                .suggestions
                .iter()
                .filter(|s| s.status == status && now - s.resolved.unwrap_or(s.at) <= within)
                .map(|s| {
                    let link = s.link.as_ref().map_or_default(|link| format!(" ({link})"));
                    format!("- {}{link}", s.title)
                })
                .collect();
            if lines.is_empty() {
                Vec::new()
            } else {
                std::iter::once(heading.to_owned())
                    .chain(lines)
                    .chain([String::new()])
                    .collect()
            }
        };
        let focus = self.setting.focus.trim();
        let focus = if focus.is_empty() {
            DEFAULT_FOCUS
        } else {
            focus
        };
        let mut lines = vec![
            format!(
                "Look around: find what is waiting on your owner and suggest up to {SUGGESTIONS_PER_LOOK} next \
                 steps for their Suggestions list."
            ),
            String::new(),
            "orcxide started this background run. This run only reads. Read files, run read-only commands \
             (`gh pr view|list|checks|diff`, `gh issue|run view|list`, `git log|show|diff|status|rev-parse|ls-files`, \
             `orcxide bot list|show`, `orcxide bot item list|show`, `orcxide automation list|show`, `orcxide repo \
             list`, `orcxide worktree ps`), and suggest. Put the subcommand first (`git -C` and `cd` are refused). \
             You may chain reads with `;`, `&&` or `||` and end one with `2>&1`; pipes, `$(...)` and other redirects \
             are refused. Anything else is refused; do not retry it, suggest it instead. Do not edit MEMORY.md or \
             any other file."
                .to_owned(),
            String::new(),
            format!("Look for: {focus}"),
            String::new(),
        ];
        lines.extend(history(
            "Still listed (suggest again with the same title and link only if still true):",
            SuggestionStatus::Open,
            OPEN_FOR,
        ));
        lines.extend(history(
            "They already started these recently: never suggest them again, in any wording:",
            SuggestionStatus::Started,
            STARTED_FOR,
        ));
        lines.extend(history(
            "They dismissed these: never suggest them again, in any wording:",
            SuggestionStatus::Dismissed,
            DISMISSED_FOR,
        ));
        lines.extend([
            "For each suggestion run `orcxide bot suggest --title '...' --why '...' --ask '...' [--link <url>]`:"
                .to_owned(),
            format!("- title: what to do, under {SUGGESTION_TITLE_MAX} characters."),
            "- why: one sentence on why now.".to_owned(),
            "- ask: the message your owner would send you to do it, written as them.".to_owned(),
            "- link: the thread, issue or pull request it is about.".to_owned(),
            "Quote each value in straight single quotes, on one line, with no apostrophe, double or curly quote inside. \
             Suggest only things with a concrete next step; if nothing is worth it, suggest nothing."
                .to_owned(),
            String::new(),
            format!(
                "When done, reply with only {} to stay silent.",
                crate::bot_quiet::BOT_QUIET_MARKER
            ),
        ]);
        lines.join("\n")
    }
}

/// The looks of the bots, a file for each beside the homes.
#[derive(Debug, Clone)]
pub struct Looks {
    directory: PathBuf,
}

impl Looks {
    pub(crate) const fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn file(&self, folder: &str) -> PathBuf {
        self.directory.join(format!("{folder}.json"))
    }

    /// # Errors
    ///
    /// When the record cannot be read.
    pub fn get(&self, folder: &str) -> Result<Look, String> {
        crate::kept::read(&self.file(folder)).map_err(|error| error.to_string())
    }

    /// Change the record; nothing is written when `act` refuses.
    ///
    /// # Errors
    ///
    /// When the record cannot be read or written, or what `act` says.
    pub fn change<T>(
        &self,
        folder: &str,
        act: impl FnOnce(&mut Look) -> Result<T, String>,
    ) -> Result<T, String> {
        crate::kept::change(&self.file(folder), act)
    }

    /// # Errors
    ///
    /// When there is a record that cannot be removed.
    pub fn remove(&self, folder: &str) -> io::Result<()> {
        match fs::remove_file(self.file(folder)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

/// Now as seconds.
#[must_use]
pub fn look_now() -> i64 {
    Timestamp::now().as_second()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::{Look, LookEvery, NewSuggestion, SuggestionStatus, suggestion_link_label};

    fn new(title: &str) -> NewSuggestion {
        NewSuggestion {
            title: title.to_owned(),
            why: "Now.".to_owned(),
            ask: "Do it.".to_owned(),
            link: None,
        }
    }

    #[test]
    fn a_look_is_due_at_its_hours_from_one_interval_on() {
        // A Monday.
        let at = |day: i8, hour: i8, minute: i8| {
            let civil = date(2026, 12, day).at(hour, minute, 0, 0);
            let at = TimeZone::UTC.to_timestamp(civil).expect("a time");
            at.to_zoned_datetime(TimeZone::UTC)
        };
        let second = |z: &jiff::ZonedDateTime| z.timestamp().as_second();
        let mut look = Look::default();
        assert_eq!(
            look.due(&at(21, 9, 0), "scout"),
            None,
            "no conversation yet"
        );
        look.armed = Some(second(&at(21, 9, 0)));
        assert_eq!(look.due(&at(21, 12, 30), "scout"), None, "not 4 hours on");
        assert_eq!(
            look.due(&at(21, 16, 30), "scout"),
            Some(second(&at(21, 16, 0)))
        );
        let next = look.next_at(&at(21, 10, 0), "scout").expect("next");
        assert!((second(&at(21, 16, 0))..second(&at(21, 16, 20))).contains(&next));
        look.runs.push(super::LookRun {
            started: second(&at(21, 15, 30)),
            ..super::LookRun::default()
        });
        assert_eq!(
            look.due(&at(21, 16, 30), "scout"),
            None,
            "looked just before"
        );
        assert_eq!(look.due(&at(26, 16, 30), "scout"), None, "a Saturday");
        look.set(|s| s.on = false, 1);
        assert_eq!(look.due(&at(22, 16, 30), "scout"), None);
        look.set(
            |s| (s.on, s.every) = (true, LookEvery::Mornings),
            second(&at(22, 9, 0)),
        );
        assert_eq!(
            look.due(&at(22, 9, 30), "scout"),
            None,
            "before it was turned on"
        );
    }

    #[test]
    fn suggestions_are_checked_and_replaced_by_the_next_look() {
        let mut look = Look::default();
        assert!(look.suggest("none", new("A"), 1).is_err());
        let first = look.begin(100);
        let one = look.suggest(&first, new("Review it"), 101).expect("taken");
        assert_eq!(
            look.suggest(&first, new("review  IT"), 102),
            Err("Already suggested in this run.".to_owned())
        );
        let two = look.suggest(&first, new("Fix it"), 102).expect("taken");
        for title in ["c", "d", "e"] {
            look.suggest(&first, new(title), 103).expect("taken");
        }
        assert!(
            look.suggest(&first, new("f"), 104)
                .unwrap_err()
                .contains("Stop here")
        );
        let secret = NewSuggestion {
            link: Some("https://example.com/?access_token=abc".to_owned()),
            ..new("g")
        };
        look.end(&first, 110, None);
        assert!(look.suggest(&first, new("late"), 111).is_err());
        look.resolve(one, SuggestionStatus::Dismissed, 120)
            .expect("dismissed");
        assert_eq!(
            look.resolve(two, SuggestionStatus::Started, 120),
            Ok("Do it.".to_owned())
        );
        assert!(look.resolve(two, SuggestionStatus::Started, 121).is_err());
        let second = look.begin(200);
        assert!(
            look.suggest(&second, new("Review it"), 201)
                .unwrap_err()
                .contains("dismissed")
        );
        assert!(
            look.suggest(&second, new("Fix it"), 201)
                .unwrap_err()
                .contains("started")
        );
        assert!(
            look.suggest(&second, secret, 201)
                .unwrap_err()
                .contains("credential")
        );
        assert!(look.prompt(202).contains("- Fix it"));
        // A failed look keeps the list; a finished one replaces it.
        look.end(&second, 210, Some("no"));
        assert_eq!(look.open(211).len(), 3);
        let third = look.begin(300);
        look.end(&third, 310, None);
        assert_eq!(look.open(311), Vec::<&super::Suggestion>::new());
    }

    #[test]
    fn ten_failed_looks_turn_it_off() {
        let mut look = Look::default();
        for at in 0..10 {
            let id = look.begin(at);
            look.end(&id, at, Some("no"));
        }
        assert!(!look.setting.on && look.turned_off);
        look.set(|s| s.on = true, 20);
        assert_eq!((look.failures, look.turned_off), (0, false));
        assert_eq!(
            suggestion_link_label("https://github.com/o/repo/pull/12/files"),
            "repo#12"
        );
        assert_eq!(
            suggestion_link_label("https://www.example.com/a?b"),
            "example.com"
        );
    }
}
