// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-calendar-read.ts
//   src/main/google/google-calendar-write.ts
//   src/main/google/google-calendar-event-target.ts
//   src/main/google/google-calendar-attendees.ts
//   src/main/google/google-calendar-free-time.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The calendar: events in a window, one in full, the calendars there are, changes to them, and times when all are
//! free. A change acts on one occurrence of a repeating event unless `--series`; guests get Google's emails unless
//! `--no-notify`.

use std::collections::{BTreeMap, HashSet};

use jiff::civil::Weekday;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::api::{Api, Body};
use super::mail::{PAGE_SIZE, read};
use super::scopes::Service;
use super::zone::{self, When};
use super::{now, text};

/// 20 pages of 250: up to 5,000 calendars.
const LIST_PAGES: usize = 20;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    summary_override: Option<String>,
    #[serde(default)]
    time_zone: Option<String>,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    access_role: Option<String>,
}

impl Entry {
    pub fn name(&self) -> &str {
        let name = self.summary_override.as_ref().or(self.summary.as_ref());
        name.map_or(&self.id, String::as_str)
    }

    fn zone_name(&self) -> String {
        self.time_zone.clone().unwrap_or_else(|| "UTC".to_owned())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Time {
    date: Option<String>,
    #[serde(rename = "dateTime")]
    moment: Option<String>,
    #[serde(rename = "timeZone")]
    zone: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Who {
    email: Option<String>,
    display_name: Option<String>,
    #[serde(rename = "self")]
    own: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entrance {
    entry_point_type: String,
    uri: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Conference {
    entry_points: Vec<Entrance>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    id: String,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    start: Time,
    #[serde(default)]
    end: Time,
    #[serde(default)]
    hangout_link: Option<String>,
    #[serde(default)]
    conference_data: Option<Conference>,
    /// Kept whole: a change of the guests sends back what Google holds of each.
    #[serde(default)]
    attendees: Vec<Value>,
    #[serde(default)]
    organizer: Option<Who>,
    #[serde(default)]
    recurrence: Option<Vec<String>>,
    #[serde(default)]
    recurring_event_id: Option<String>,
    #[serde(default)]
    html_link: Option<String>,
}

fn said<'a>(guest: &'a Value, field: &str) -> &'a str {
    guest[field].as_str().unwrap_or_default()
}

fn flag(guest: &Value, field: &str) -> bool {
    guest[field].as_bool().unwrap_or(false)
}

/// An address of the API of the calendar, each part written as one part of the path.
fn url(api: &Api, parts: &[&str], query: &[(&str, &str)]) -> Result<String, String> {
    let mut url = url::Url::parse(&api.host.ends.calendar).map_err(|error| error.to_string())?;
    url.path_segments_mut()
        .map_err(|()| "That is no address.".to_owned())?
        .extend(parts);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    Ok(url.into())
}

fn entries(api: &Api) -> Result<Vec<Entry>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Page {
        #[serde(default)]
        items: Vec<Entry>,
        next_page_token: Option<String>,
    }
    let mut all = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..LIST_PAGES {
        let mut query = vec![("maxResults", "250")];
        query.extend(token.as_deref().map(|token| ("pageToken", token)));
        let at = url(api, &["users", "me", "calendarList"], &query)?;
        let page: Page = read(api.get(Service::Calendar, &at)?)?;
        all.extend(page.items);
        token = page.next_page_token;
        if token.is_none() {
            return Ok(all);
        }
    }
    Err("The calendar list exceeds the 20-page limit, so the listing is incomplete. Pass a calendar id instead of a name.".to_owned())
}

/// The calendar that is named by its id or its name; the primary one when none is named.
fn pick(api: &Api, wanted: Option<&str>) -> Result<Entry, String> {
    let id = wanted
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .unwrap_or("primary");
    let looks_like_id = id == "primary" || id.contains('@');
    if looks_like_id {
        let at = url(api, &["users", "me", "calendarList", id], &[])?;
        if let Some(found) = api.find(Service::Calendar, &at)? {
            return read(found);
        }
    }
    let name = id.to_lowercase();
    let mut matches: Vec<Entry> = entries(api)?
        .into_iter()
        .filter(|entry| entry.name().to_lowercase() == name)
        .collect();
    if matches.len() > 1 {
        let ids: Vec<&str> = matches.iter().map(|entry| entry.id.as_str()).collect();
        return Err(format!(
            "Several calendars are named \"{id}\"; pass one's id: {}.",
            ids.join(", ")
        ));
    }
    matches.pop().ok_or_else(|| {
        if looks_like_id {
            format!(
                "{} has no calendar {id}. `orcxide calendar list --calendars` lists them.",
                api.email
            )
        } else {
            format!(
                "No calendar is named \"{id}\". `orcxide calendar list --calendars` lists them."
            )
        }
    })
}

fn find_event(api: &Api, calendar: &Entry, id: &str) -> Result<Option<Event>, String> {
    let at = url(api, &["calendars", &calendar.id, "events", id], &[])?;
    api.find(Service::Calendar, &at)?.map(read).transpose()
}

/// `calendar:<calendar id>:event:<event id>` as list prints it; a bare event id is on `--calendar`.
fn parse_ref<'a>(
    given: &'a str,
    calendar: Option<&'a str>,
) -> Result<(Option<&'a str>, &'a str), String> {
    let trimmed = given.trim();
    let fine =
        |id: &str| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let typed = trimmed
        .strip_prefix("calendar:")
        .and_then(|rest| rest.rsplit_once(":event:"))
        .filter(|(calendar, id)| !calendar.is_empty() && fine(id));
    if let Some((calendar, id)) = typed {
        return Ok((Some(calendar), id));
    }
    if fine(trimmed) {
        return Ok((calendar, trimmed));
    }
    Err(format!(
        "\"{}\" isn't an event id. Use the calendar:…:event:… ref `orcxide calendar list` prints.",
        text::clip(trimmed, 80)
    ))
}

/// The event that a ref names. Google keeps a deleted one as a cancelled tombstone.
fn live(api: &Api, given: &str, calendar: Option<&str>) -> Result<(Entry, Event), String> {
    let (calendar, id) = parse_ref(given, calendar)?;
    let calendar = pick(api, calendar)?;
    let event = find_event(api, &calendar, id)?
        .ok_or_else(|| format!("There is no such event on {}.", calendar.name()))?;
    if event.status.as_deref() == Some("cancelled") {
        return Err(format!("That event on {} was cancelled.", calendar.name()));
    }
    Ok((calendar, event))
}

#[derive(Debug, Clone, Serialize)]
pub struct Guest {
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub response: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub organizer: bool,
    #[serde(rename = "self", skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    #[serde(rename = "ref")]
    pub id: String,
    pub title: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meet_url: Option<String>,
    pub attendees: Vec<Guest>,
    pub recurring: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organizer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html_link: Option<String>,
}

fn summary(calendar: &str, event: &Event) -> Summary {
    let video = event.conference_data.as_ref().and_then(|c| {
        c.entry_points
            .iter()
            .find(|entry| entry.entry_point_type == "video")
    });
    let time = |time: &Time| {
        let said = time.moment.clone().or_else(|| time.date.clone());
        said.unwrap_or_default()
    };
    Summary {
        id: format!("calendar:{calendar}:event:{}", event.id),
        title: event
            .summary
            .clone()
            .unwrap_or_else(|| "(no title)".to_owned()),
        start: time(&event.start),
        end: time(&event.end),
        all_day: event.start.moment.is_none(),
        location: event.location.clone().filter(|l| !l.is_empty()),
        meet_url: event
            .hangout_link
            .clone()
            .or_else(|| video.map(|v| v.uri.clone())),
        attendees: event
            .attendees
            .iter()
            .map(|guest| Guest {
                email: said(guest, "email").to_owned(),
                name: guest["displayName"].as_str().map(str::to_owned),
                response: guest["responseStatus"]
                    .as_str()
                    .unwrap_or("needsAction")
                    .to_owned(),
                organizer: flag(guest, "organizer"),
                own: flag(guest, "self"),
            })
            .collect(),
        recurring: event.recurring_event_id.is_some() || event.recurrence.is_some(),
        status: event.status.clone(),
        description: None,
        organizer: None,
        html_link: None,
    }
}

#[derive(Debug, Serialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

fn named(entry: &Entry) -> Named {
    Named {
        id: entry.id.clone(),
        name: entry.name().to_owned(),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub account: String,
    pub now: i64,
    pub time_zone: String,
    pub calendar: Named,
    pub from: String,
    pub to: String,
    pub events: Vec<Summary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page_token: Option<String>,
}

/// What `calendar list` was given.
#[derive(Debug, Default)]
pub struct Window<'a> {
    pub calendar: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub page: Option<&'a str>,
}

fn bound(value: &str, zone: &jiff::tz::TimeZone, end: bool) -> Result<String, String> {
    zone::window(value, zone, end).ok_or_else(|| {
        format!(
            "{} takes a day (2026-11-03) or a time (2026-11-03T09:00 in the calendar's zone, or with an offset like 2026-11-03T09:00-05:00).",
            if end { "--to" } else { "--from" }
        )
    })
}

pub fn list(api: &Api, asked: &Window) -> Result<Listed, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Page {
        #[serde(default)]
        items: Vec<Event>,
        next_page_token: Option<String>,
    }
    let calendar = pick(api, asked.calendar)?;
    let time_zone = calendar.zone_name();
    let zone = zone::zone(&time_zone);
    let now = now();
    let today = zone::at(now, &zone).date();
    let from = match asked.from {
        Some(from) => bound(from, &zone, false)?,
        None => zone::midnight(today, &zone),
    };
    // A start to come moves the default window; a start gone by still reads through tomorrow.
    let start = zone::instant(&from).unwrap_or(now);
    let last = zone::at(now.max(start), &zone).date();
    let to = match asked.to {
        Some(to) => bound(to, &zone, true)?,
        None => zone::midnight(zone::add_days(last, 2), &zone),
    };
    let most = PAGE_SIZE.to_string();
    let mut query = vec![
        ("timeMin", from.as_str()),
        ("timeMax", to.as_str()),
        ("singleEvents", "true"),
        ("orderBy", "startTime"),
        ("maxResults", most.as_str()),
    ];
    query.extend(asked.page.map(|page| ("pageToken", page)));
    let at = url(api, &["calendars", &calendar.id, "events"], &query)?;
    let page: Page = read(api.get(Service::Calendar, &at)?)?;
    let events = page
        .items
        .iter()
        .filter(|event| event.status.as_deref() != Some("cancelled"))
        .map(|event| summary(&calendar.id, event))
        .collect();
    Ok(Listed {
        account: api.email.clone(),
        now,
        time_zone,
        calendar: named(&calendar),
        from,
        to,
        events,
        next_page_token: page.next_page_token,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct One {
    pub account: String,
    pub now: i64,
    pub time_zone: String,
    pub calendar: Named,
    pub event: Summary,
}

pub fn get(api: &Api, given: &str, calendar: Option<&str>) -> Result<One, String> {
    let (calendar, event) = live(api, given, calendar)?;
    let organizer = event.organizer.as_ref();
    let organizer = organizer.and_then(|o| o.display_name.clone().or_else(|| o.email.clone()));
    Ok(One {
        account: api.email.clone(),
        now: now(),
        time_zone: calendar.zone_name(),
        calendar: named(&calendar),
        event: Summary {
            description: event.description.clone().filter(|d| !d.is_empty()),
            organizer,
            html_link: event.html_link.clone(),
            ..summary(&calendar.id, &event)
        },
    })
}

#[derive(Debug, Serialize)]
pub struct OneCalendar {
    pub id: String,
    pub name: String,
    pub primary: bool,
    pub access: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calendars {
    pub account: String,
    pub now: i64,
    pub time_zone: String,
    #[serde(rename = "calendars")]
    pub all: Vec<OneCalendar>,
}

pub fn calendars(api: &Api) -> Result<Calendars, String> {
    let all = entries(api)?;
    let primary = all.iter().find(|entry| entry.primary);
    Ok(Calendars {
        account: api.email.clone(),
        now: now(),
        time_zone: primary.map_or_else(|| "UTC".to_owned(), Entry::zone_name),
        all: all
            .iter()
            .map(|entry| OneCalendar {
                id: entry.id.clone(),
                name: entry.name().to_owned(),
                primary: entry.primary,
                access: entry
                    .access_role
                    .clone()
                    .unwrap_or_else(|| "reader".to_owned()),
            })
            .collect(),
    })
}

/// What `calendar create` and `update` were given.
#[derive(Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "the switches of the command")]
pub struct Fields {
    pub calendar: Option<String>,
    pub title: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub duration: Option<String>,
    pub all_day: bool,
    pub zone: Option<String>,
    pub place: Option<String>,
    pub body: Option<String>,
    pub with: Vec<String>,
    pub without: Vec<String>,
    pub meet: bool,
    pub notify: bool,
    pub repeat: Option<String>,
    pub series: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Written {
    pub account: String,
    pub now: i64,
    pub time_zone: String,
    pub calendar: Named,
    pub event: Summary,
    pub action: &'static str,
    pub series: bool,
    pub notified: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<bool>,
}

fn written(
    api: &Api,
    calendar: &Entry,
    event: &Event,
    action: &'static str,
    series: bool,
    notified: Vec<String>,
) -> Written {
    Written {
        account: api.email.clone(),
        now: now(),
        time_zone: calendar.zone_name(),
        calendar: named(calendar),
        event: summary(&calendar.id, event),
        action,
        series,
        notified,
        response: None,
        cancelled: None,
    }
}

/// The guests that Google emails about a change: all but this account, when they are told.
fn guests(event: &Event, notify: bool) -> Vec<String> {
    event
        .attendees
        .iter()
        .filter(|guest| notify && !flag(guest, "self"))
        .map(|guest| said(guest, "email").to_owned())
        .collect()
}

/// `--with` entries, as `sam@x.com` or `"Lee, Sam" <sam@x.com>`, as addresses in lower case.
fn addresses(entries: &[String]) -> Result<Vec<String>, String> {
    entries
        .iter()
        .map(|entry| {
            if text::several_mailboxes(entry) {
                return Err(format!(
                    "\"{}\" names more than one email address. Put a comma between attendees.",
                    text::clip(entry, 80)
                ));
            }
            text::mailbox(entry)
                .filter(|email| text::plausible(email))
                .ok_or_else(|| {
                    format!(
                        "\"{}\" isn't an email address. `orcxide contacts find <name>` looks one up.",
                        text::clip(entry, 80)
                    )
                })
        })
        .collect()
}

fn write_url(
    api: &Api,
    calendar: &str,
    event: Option<&str>,
    notify: bool,
) -> Result<String, String> {
    let mut parts = vec!["calendars", calendar, "events"];
    parts.extend(event);
    let query = [
        ("conferenceDataVersion", "1"),
        ("sendUpdates", if notify { "all" } else { "none" }),
    ];
    url(api, &parts, &query)
}

fn meet_request() -> Result<Value, String> {
    let id = crate::bot_tool_oauth::random().map_err(|error| error.to_string())?;
    Ok(
        json!({"createRequest": {"requestId": id, "conferenceSolutionKey": {"type": "hangoutsMeet"}}}),
    )
}

/// Google's start and end for a time with a length or an end; the last day of an all-day event is included.
fn start_and_end(
    start: When,
    end: Option<When>,
    minutes: Option<i64>,
    time_zone: &str,
) -> Result<(Value, Value), String> {
    match start {
        When::Day(first) => {
            if minutes.is_some() {
                return Err("An all-day event takes --end <day>, not --duration.".to_owned());
            }
            let last = match end {
                None => first,
                Some(When::Day(last)) => last,
                Some(When::Time(_)) => {
                    return Err("An all-day event ends on a day: --end 2026-11-06.".to_owned());
                }
            };
            if last < first {
                return Err("--end is before --start.".to_owned());
            }
            // Google's end of an all-day event is the day after the last one.
            let after = zone::add_days(last, 1).to_string();
            Ok((json!({"date": first.to_string()}), json!({"date": after})))
        }
        When::Time(from) => {
            let to = match end {
                Some(When::Day(_)) => {
                    return Err("Give --end as a time too, or use --duration.".to_owned());
                }
                Some(When::Time(to)) => to,
                None => from + minutes.unwrap_or(zone::DEFAULT_MINUTES) * 60_000,
            };
            if to <= from {
                return Err("--end is before --start.".to_owned());
            }
            let time = |ms| json!({"dateTime": zone::iso(ms), "timeZone": time_zone});
            Ok((time(from), time(to)))
        }
    }
}

pub fn create(api: &Api, fields: &Fields) -> Result<Written, String> {
    let title = fields
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let title = title.ok_or("Give it a --title.")?;
    let start = fields.start.as_deref();
    let start =
        start.ok_or("Say when with --start (2026-11-04T10:00, or a day with --all-day).")?;
    let calendar = pick(api, fields.calendar.as_deref())?;
    let time_zone = match &fields.zone {
        Some(name) => zone::valid_zone(name)?,
        None => calendar.zone_name(),
    };
    let zone = zone::zone(&time_zone);
    let start = zone::event_time(start, &zone, "--start")?;
    zone::check_all_day(start, fields.all_day, false)?;
    let end = fields.end.as_deref();
    let end = end
        .map(|end| zone::event_time(end, &zone, "--end"))
        .transpose()?;
    if end.is_some() && fields.duration.is_some() {
        return Err("Pick one: --end or --duration.".to_owned());
    }
    let minutes = fields.duration.as_deref().map(zone::duration).transpose()?;
    let repeat = fields.repeat.as_deref().map(zone::recurrence).transpose()?;
    let guests_of = addresses(&fields.with)?;
    let (start, end) = start_and_end(start, end, minutes, &time_zone)?;
    let mut event = json!({"summary": title, "start": start, "end": end});
    if let Some(place) = fields.place.as_deref().filter(|p| !p.is_empty()) {
        event["location"] = json!(place);
    }
    if let Some(body) = fields.body.as_deref().filter(|b| !b.is_empty()) {
        event["description"] = json!(body);
    }
    if !guests_of.is_empty() {
        let all: Vec<Value> = guests_of
            .iter()
            .map(|email| json!({"email": email}))
            .collect();
        event["attendees"] = json!(all);
    }
    if let Some(repeat) = &repeat {
        event["recurrence"] = json!([repeat]);
    }
    if fields.meet {
        event["conferenceData"] = meet_request()?;
    }
    let at = write_url(api, &calendar.id, None, fields.notify)?;
    let made: Event = read(api.send(Service::Calendar, "POST", &at, &Body::Json(event), None)?)?;
    let notified = guests(&made, fields.notify);
    Ok(written(
        api,
        &calendar,
        &made,
        "created",
        repeat.is_some(),
        notified,
    ))
}

/// The event that a change acts on: the occurrence named, or its whole series with `--series`.
fn target(
    api: &Api,
    given: &str,
    calendar: Option<&str>,
    series: bool,
) -> Result<(Entry, Event), String> {
    let (calendar, event) = live(api, given, calendar)?;
    if series {
        if let Some(id) = &event.recurring_event_id {
            let all = find_event(api, &calendar, id)?.ok_or("That repeating event is gone.")?;
            return Ok((calendar, all));
        }
        if event.recurrence.is_none() {
            return Err("That event doesn't repeat; drop --series.".to_owned());
        }
    } else if event.recurrence.is_some() {
        return Err("That is a whole repeating event. Add --series to change every occurrence, or use one occurrence’s ref from `orcxide calendar list`.".to_owned());
    }
    Ok((calendar, event))
}

/// The length of an event: minutes, or whole days.
fn length(event: &Event) -> (Option<i64>, i64) {
    let date = |time: &Time| time.date.as_deref().and_then(zone::day);
    if let (Some(start), Some(end)) = (date(&event.start), date(&event.end)) {
        let days = start
            .until(end)
            .map_or(1, |span| i64::from(span.get_days()));
        return (None, days.max(1));
    }
    let at = |time: &Time| time.moment.as_deref().and_then(zone::instant);
    let minutes = at(&event.start)
        .zip(at(&event.end))
        .map_or(zone::DEFAULT_MINUTES, |(start, end)| (end - start) / 60_000);
    (Some(minutes), 0)
}

/// The new start and end of an event that is moved.
fn moved(event: &Event, fields: &Fields, time_zone: &str) -> Result<(Value, Value), String> {
    let zone = zone::zone(time_zone);
    let (minutes, days) = length(event);
    let was_all_day = minutes.is_none();
    let old = event
        .start
        .moment
        .as_deref()
        .or(event.start.date.as_deref());
    let start = fields.start.as_deref().or(old).unwrap_or_default();
    let start = zone::event_time(start, &zone, "--start")?;
    // A day alone would drop a timed event's time, so making it all-day takes --all-day.
    zone::check_all_day(start, fields.all_day, was_all_day)?;
    let switched = matches!(start, When::Day(_)) != was_all_day;
    let end = fields.end.as_deref();
    let end = end
        .map(|end| zone::event_time(end, &zone, "--end"))
        .transpose()?;
    let asked = fields.duration.as_deref().map(zone::duration).transpose()?;
    // A moved start keeps the length; a switch to or from all-day takes the default one.
    let (end, minutes) = if end.is_some() || asked.is_some() || switched {
        (end, asked)
    } else if let When::Day(first) = start {
        (Some(When::Day(zone::add_days(first, days - 1))), None)
    } else {
        (None, minutes)
    };
    let (mut start, mut end) = start_and_end(start, end, minutes, time_zone)?;
    // PATCH merges into what is stored, so a switch clears the fields of the old kind.
    if switched {
        for time in [&mut start, &mut end] {
            if was_all_day {
                time["date"] = Value::Null;
            } else {
                time["dateTime"] = Value::Null;
                time["timeZone"] = Value::Null;
            }
        }
    }
    Ok((start, end))
}

pub fn update(api: &Api, given: &str, fields: &Fields) -> Result<Written, String> {
    if fields.end.is_some() && fields.duration.is_some() {
        return Err("Pick one: --end or --duration.".to_owned());
    }
    // Without a day, --all-day would be dropped and the event would stay timed.
    if fields.all_day && fields.start.is_none() {
        return Err("--all-day takes days: --start 2026-11-05 [--end 2026-11-06].".to_owned());
    }
    let (calendar, event) = target(api, given, fields.calendar.as_deref(), fields.series)?;
    let time_zone = match &fields.zone {
        Some(name) => zone::valid_zone(name)?,
        None => event
            .start
            .zone
            .clone()
            .unwrap_or_else(|| calendar.zone_name()),
    };
    let mut patch = Map::new();
    if let Some(title) = &fields.title {
        patch.insert("summary".into(), json!(title.trim()));
    }
    if let Some(place) = &fields.place {
        patch.insert("location".into(), json!(place));
    }
    if let Some(body) = &fields.body {
        patch.insert("description".into(), json!(body));
    }
    let times = [&fields.start, &fields.end, &fields.duration, &fields.zone];
    if times.iter().any(|one| one.is_some()) {
        let (start, end) = moved(&event, fields, &time_zone)?;
        patch.insert("start".into(), start);
        patch.insert("end".into(), end);
    }
    if !fields.with.is_empty() || !fields.without.is_empty() {
        let add = addresses(&fields.with)?;
        let drop: HashSet<String> = addresses(&fields.without)?.into_iter().collect();
        let mut kept: Vec<Value> = event
            .attendees
            .iter()
            .filter(|guest| !drop.contains(&said(guest, "email").to_lowercase()))
            .cloned()
            .collect();
        let known: HashSet<String> = kept
            .iter()
            .map(|g| said(g, "email").to_lowercase())
            .collect();
        let new = add.iter().filter(|email| !known.contains(*email));
        kept.extend(new.map(|email| json!({"email": email})));
        patch.insert("attendees".into(), json!(kept));
    }
    if fields.meet && event.hangout_link.is_none() && event.conference_data.is_none() {
        patch.insert("conferenceData".into(), meet_request()?);
    }
    if patch.is_empty() {
        return Err("Nothing to change: pass --title, --start, --end, --duration, --where, --body, --with, --without or --meet.".to_owned());
    }
    let at = write_url(api, &calendar.id, Some(&event.id), fields.notify)?;
    let body = Body::Json(Value::Object(patch));
    let done = api.send(
        Service::Calendar,
        "PATCH",
        &at,
        &body,
        event.etag.as_deref(),
    )?;
    let done: Event = read(done)?;
    let notified = guests(&done, fields.notify);
    let series = done.recurrence.is_some();
    Ok(written(api, &calendar, &done, "updated", series, notified))
}

pub fn delete(
    api: &Api,
    given: &str,
    calendar: Option<&str>,
    series: bool,
    notify: bool,
) -> Result<Written, String> {
    let (calendar, event) = target(api, given, calendar, series)?;
    let at = write_url(api, &calendar.id, Some(&event.id), notify)?;
    api.send(
        Service::Calendar,
        "DELETE",
        &at,
        &Body::None,
        event.etag.as_deref(),
    )?;
    // Only a cancel by the organizer reaches the guests; anyone else just takes it off their calendar.
    let organizer = event.organizer.as_ref().is_some_and(|o| o.own);
    let notified = if organizer {
        guests(&event, notify)
    } else {
        Vec::new()
    };
    let series = event.recurrence.is_some();
    Ok(Written {
        cancelled: Some(organizer),
        ..written(api, &calendar, &event, "deleted", series, notified)
    })
}

pub fn respond(
    api: &Api,
    given: &str,
    answer: &str,
    calendar: Option<&str>,
    series: bool,
) -> Result<Written, String> {
    let response = match answer {
        "accept" => "accepted",
        "decline" => "declined",
        "maybe" => "tentative",
        _ => return Err("Answer accept, decline or maybe.".to_owned()),
    };
    let (calendar, event) = target(api, given, calendar, series)?;
    let own = event.attendees.iter().find(|guest| flag(guest, "self"));
    let own = own.ok_or_else(|| {
        format!(
            "{} isn't invited to that event, so there is nothing to answer.",
            api.email
        )
    })?;
    if flag(own, "organizer") {
        return Err(format!(
            "{} organizes that event, so there is nothing to answer.",
            api.email
        ));
    }
    let all: Vec<Value> = event
        .attendees
        .iter()
        .cloned()
        .map(|mut guest| {
            if flag(&guest, "self") {
                guest["responseStatus"] = json!(response);
            }
            guest
        })
        .collect();
    let at = write_url(api, &calendar.id, Some(&event.id), true)?;
    let body = Body::Json(json!({"attendees": all}));
    let done = api.send(
        Service::Calendar,
        "PATCH",
        &at,
        &body,
        event.etag.as_deref(),
    )?;
    let done: Event = read(done)?;
    let series = done.recurrence.is_some();
    Ok(Written {
        response: Some(response),
        ..written(api, &calendar, &done, "responded", series, Vec::new())
    })
}

const MAX_DAYS: i64 = 14;
const DEFAULT_DAYS: i64 = 7;
const MAX_PEOPLE: usize = 49;
const MAX_SLOTS: usize = 10;
const PER_DAY: usize = 3;
/// Picks of a day sit at least this far apart, so that the choices differ.
const SPREAD: i64 = 90 * 60_000;
const DAY: i64 = 86_400_000;

#[derive(Debug, Serialize)]
pub struct Hours {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Serialize)]
pub struct Unknown {
    pub email: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct Slot {
    pub start: String,
    pub end: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggested {
    pub account: String,
    pub now: i64,
    pub time_zone: String,
    pub duration_minutes: i64,
    pub hours: Hours,
    pub from: String,
    pub to: String,
    pub people: Vec<String>,
    pub unknown: Vec<Unknown>,
    pub slots: Vec<Slot>,
}

fn hours(value: Option<&str>) -> Result<Hours, String> {
    let clock = |text: &str| {
        let (hours, minutes) = text.trim().split_once(':')?;
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        let fine = digits(hours) && hours.len() <= 2 && digits(minutes) && minutes.len() == 2;
        (fine && minutes < "60").then(|| format!("{hours:0>2}:{minutes}"))
    };
    let range = value.unwrap_or("09:00-17:00");
    range
        .split_once('-')
        .and_then(|(from, to)| Some((clock(from)?, clock(to)?)))
        .filter(|(from, to)| from < to && to.as_str() <= "24:00")
        .map(|(from, to)| Hours { from, to })
        .ok_or_else(|| "--hours takes a range like 09:00-17:00.".to_owned())
}

/// What `calendar suggest-time` was given.
#[derive(Debug, Default)]
pub struct Wanted<'a> {
    pub with: Vec<String>,
    pub duration: &'a str,
    pub hours: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
}

#[derive(Deserialize)]
struct Span {
    start: String,
    end: String,
}
#[derive(Deserialize)]
struct Refused {
    reason: Option<String>,
}
#[derive(Deserialize)]
struct Busy {
    #[serde(default)]
    busy: Vec<Span>,
    #[serde(default)]
    errors: Vec<Refused>,
}
#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    calendars: BTreeMap<String, Busy>,
}
/// Spans of time, from and to.
type Spans = Vec<(i64, i64)>;

/// The times that are taken, and whose calendar Google would not show: that one is unknown, never free.
fn busy_times(
    calendars: &BTreeMap<String, Busy>,
    people: &[String],
) -> Result<(Spans, Vec<Unknown>), String> {
    let mine = calendars.get("primary");
    if mine.is_none_or(|mine| !mine.errors.is_empty()) {
        return Err("Google wouldn't share this account's own free/busy. Try again.".to_owned());
    }
    let mut unknown = Vec::new();
    let mut busy = Vec::new();
    for id in std::iter::once("primary").chain(people.iter().map(String::as_str)) {
        match calendars.get(id) {
            Some(entry) if entry.errors.is_empty() => busy.extend(
                entry
                    .busy
                    .iter()
                    .filter_map(|span| zone::instant(&span.start).zip(zone::instant(&span.end))),
            ),
            entry => {
                let reason = entry.map_or(Some("notFound"), |entry| {
                    entry.errors.iter().find_map(|e| e.reason.as_deref())
                });
                let reason = match reason {
                    Some("notFound") => "orcxide can't see their calendar".to_owned(),
                    Some("groupTooBig") => "that group is too big to check".to_owned(),
                    Some("tooManyCalendarsRequested") => "too many people at once".to_owned(),
                    Some(other) => format!("Google said {other}"),
                    None => "Google couldn't share their availability".to_owned(),
                };
                unknown.push(Unknown {
                    email: id.to_owned(),
                    reason,
                });
            }
        }
    }
    Ok((busy, unknown))
}

pub fn suggest(api: &Api, wanted: &Wanted) -> Result<Suggested, String> {
    let me = api.email.to_lowercase();
    let mut seen = HashSet::from([me]);
    let mut people = addresses(&wanted.with)?;
    people.retain(|email| seen.insert(email.clone()));
    if people.len() > MAX_PEOPLE {
        return Err(format!("Check up to {MAX_PEOPLE} people at once."));
    }
    let minutes = zone::duration(wanted.duration)?;
    let hours = hours(wanted.hours)?;
    let calendar = pick(api, None)?;
    let time_zone = calendar.zone_name();
    let zone = zone::zone(&time_zone);
    let now = now();
    let at = |value: &str, end| {
        let said = bound(value, &zone, end)?;
        zone::instant(&said).ok_or_else(|| "That is no time.".to_owned())
    };
    let from = wanted.from.map(|from| at(from, false)).transpose()?;
    let from = from.map_or(now, |from| from.max(now));
    let to = if let Some(to) = wanted.to {
        at(to, true)?
    } else {
        let last = zone::add_days(zone::at(from, &zone).date(), DEFAULT_DAYS);
        zone::zoned(last, "00:00", &zone)
    };
    let to = to.min(from + MAX_DAYS * DAY);
    if to <= from {
        return Err("That window is already over; pick days ahead.".to_owned());
    }
    let items: Vec<Value> = std::iter::once("primary")
        .chain(people.iter().map(String::as_str))
        .map(|id| json!({"id": id}))
        .collect();
    let asked = json!({"timeMin": zone::iso(from), "timeMax": zone::iso(to), "timeZone": time_zone, "items": items});
    let at = url(api, &["freeBusy"], &[])?;
    let answer: Answer = read(api.lookup(Service::Calendar, &at, asked)?)?;
    let (busy, unknown) = busy_times(&answer.calendars, &people)?;
    let slots = free(from, to, minutes, &hours, &zone, &busy);
    Ok(Suggested {
        account: api.email.clone(),
        now,
        time_zone,
        duration_minutes: minutes,
        hours,
        from: zone::iso(from),
        to: zone::iso(to),
        people,
        unknown,
        slots,
    })
}

/// Free times on weekdays between the hours of the zone.
fn free(
    from: i64,
    to: i64,
    minutes: i64,
    hours: &Hours,
    zone: &jiff::tz::TimeZone,
    busy: &[(i64, i64)],
) -> Vec<Slot> {
    let length = minutes * 60_000;
    let step = if minutes < 30 { 15 } else { 30 } * 60_000;
    let mut slots = Vec::new();
    let mut day = zone::at(from, zone).date();
    while slots.len() < MAX_SLOTS && zone::zoned(day, "00:00", zone) < to {
        if !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday) {
            let open = zone::zoned(day, &hours.from, zone);
            let close = if hours.to == "24:00" {
                zone::zoned(zone::add_days(day, 1), "00:00", zone)
            } else {
                zone::zoned(day, &hours.to, zone)
            }
            .min(to);
            let (mut picked, mut last) = (0, None::<i64>);
            let mut start = open;
            while start + length <= close && picked < PER_DAY && slots.len() < MAX_SLOTS {
                let end = start + length;
                let free = start >= from
                    && last.is_none_or(|last| start >= last + SPREAD)
                    && !busy.iter().any(|&(a, b)| a < end && b > start);
                if free {
                    slots.push(Slot {
                        start: zone::iso(start),
                        end: zone::iso(end),
                    });
                    picked += 1;
                    last = Some(start);
                }
                start += step;
            }
        }
        day = zone::add_days(day, 1);
    }
    slots
}
