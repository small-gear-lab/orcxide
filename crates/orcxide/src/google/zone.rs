// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-time-zone.ts
//   src/main/google/google-event-time.ts
//   src/shared/validation/calendar-date.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The days, times and lengths that the commands of the calendar take, each read in the time zone of the calendar:
//! "today" is that zone's day, not this computer's.

use jiff::civil::{Date, DateTime};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{Span, Timestamp, ZonedDateTime};

/// An event's length when only its start is given.
pub const DEFAULT_MINUTES: i64 = 30;

/// The zone of that name, else UTC.
pub fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or(TimeZone::UTC)
}

/// The IANA name that `value` gives.
pub fn valid_zone(value: &str) -> Result<String, String> {
    TimeZone::get(value.trim())
        .ok()
        .and_then(|zone| zone.iana_name().map(str::to_owned))
        .ok_or_else(|| {
            format!("\"{value}\" isn't a time zone; use an IANA name like America/New_York.")
        })
}

pub fn at(ms: i64, zone: &TimeZone) -> ZonedDateTime {
    Timestamp::from_millisecond(ms)
        .unwrap_or_default()
        .to_zoned_datetime(zone.clone())
}

/// As `toISOString` of JavaScript writes an instant.
pub fn iso(ms: i64) -> String {
    let at = Timestamp::from_millisecond(ms).unwrap_or_default();
    at.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string()
}

/// The instant of an RFC 3339 time.
pub fn instant(text: &str) -> Option<i64> {
    text.parse::<Timestamp>()
        .ok()
        .map(Timestamp::as_millisecond)
}

/// A day as `YYYY-MM-DD`.
pub fn day(text: &str) -> Option<Date> {
    let shaped = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    shaped.then(|| text.parse().ok()).flatten()
}

pub fn add_days(date: Date, days: i64) -> Date {
    date.checked_add(Span::new().days(days)).unwrap_or(date)
}

/// A wall-clock time without an offset, as `2026-11-04T10:00`: its date, its clock, and whether it is one.
fn local(text: &str) -> Option<(&str, &str)> {
    let (date, clock) = text.split_at_checked(10)?;
    let clock = clock.strip_prefix(['T', ' '])?;
    let bytes = clock.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|r| r.iter().all(u8::is_ascii_digit))
    };
    let pair = |at: usize| bytes.get(at) == Some(&b':') && digits(at + 1..at + 3);
    let length = match bytes.len() {
        5 => true,
        8 => pair(5),
        n if n > 9 => pair(5) && bytes[8] == b'.' && digits(9..n),
        _ => false,
    };
    (day(date).is_some() && digits(0..2) && pair(2) && length).then_some((date, clock))
}

fn with_offset(text: &str) -> bool {
    let Some((head, offset)) = text
        .strip_suffix(['Z', 'z'])
        .map(|head| (head, ""))
        .or_else(|| {
            let at = text.rfind(['+', '-']).filter(|&at| at > 10)?;
            Some((&text[..at], &text[at + 1..]))
        })
    else {
        return false;
    };
    let digits = offset.replace(':', "");
    (offset.is_empty() || (digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit())))
        && head.as_bytes().get(10) == Some(&b'T')
        && local(head).is_some()
}

/// The instant of a wall clock in the zone. `None` for one that the zone skips, unless `jump` asks for the instant at
/// which the clocks jump past it.
fn wall(clock: DateTime, zone: &TimeZone, jump: bool) -> Option<i64> {
    let found = zone.to_ambiguous_timestamp(clock);
    if matches!(found.offset(), AmbiguousOffset::Gap { .. }) {
        if !jump {
            return None;
        }
        let before = found.earlier().ok()?;
        let change = zone.following(before).next()?;
        return Some(change.timestamp().as_millisecond());
    }
    Some(found.compatible().ok()?.as_millisecond())
}

/// The instant that a time names: a bare wall-clock time is read in the zone, else it needs an offset.
pub fn time_instant(text: &str, zone: &TimeZone, jump: bool) -> Option<i64> {
    if local(text).is_some() {
        return wall(text.replacen(' ', "T", 1).parse().ok()?, zone, jump);
    }
    with_offset(text).then(|| instant(text)).flatten()
}

/// The instant of `clock` (`HH:MM`) of a day in the zone.
pub fn zoned(date: Date, clock: &str, zone: &TimeZone) -> i64 {
    let Ok(clock) = format!("{date}T{clock}").parse::<DateTime>() else {
        return 0;
    };
    wall(clock, zone, true).unwrap_or(0)
}

/// Midnight at the start of a day in the zone, as RFC 3339.
pub fn midnight(date: Date, zone: &TimeZone) -> String {
    let seconds = at(zoned(date, "00:00", zone), zone).offset().seconds();
    // Where the clocks skip midnight, the day starts as the old offset reaches 00:00.
    let skipped = matches!(
        zone.to_ambiguous_timestamp(date.at(0, 0, 0, 0)).offset(),
        AmbiguousOffset::Gap { .. }
    );
    let seconds = if skipped {
        at(zoned(date, "00:00", zone) - 1, zone).offset().seconds()
    } else {
        seconds
    };
    if seconds == 0 {
        return format!("{date}T00:00:00Z");
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.unsigned_abs() / 60;
    format!(
        "{date}T00:00:00{sign}{:02}:{:02}",
        minutes / 60,
        minutes % 60
    )
}

/// Whether a text starts with a date that no calendar has.
fn impossible_date(text: &str) -> bool {
    let Some(start) = text.get(..10) else {
        return false;
    };
    let shaped = start.bytes().enumerate().all(|(i, b)| {
        if i == 4 || i == 7 {
            b == b'-'
        } else {
            b.is_ascii_digit()
        }
    });
    shaped && day(start).is_none()
}

/// A `--from` or `--to` as Google takes it: a day, its midnight in the zone (a `--to` day is included), or a time.
pub fn window(value: &str, zone: &TimeZone, end: bool) -> Option<String> {
    let value = value.trim();
    if impossible_date(value) {
        return None;
    }
    if let Some(date) = day(value) {
        return Some(midnight(if end { add_days(date, 1) } else { date }, zone));
    }
    time_instant(value, zone, true).map(iso)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Day(Date),
    Time(i64),
}

pub fn event_time(value: &str, zone: &TimeZone, flag: &str) -> Result<When, String> {
    let value = value.trim();
    if impossible_date(value) {
        return Err(format!(
            "{flag} takes a real calendar date; {} is not one.",
            &value[..10]
        ));
    }
    if let Some(date) = day(value) {
        return Ok(When::Day(date));
    }
    if let Some(ms) = time_instant(value, zone, false) {
        return Ok(When::Time(ms));
    }
    if let Some((_, clock)) = local(value) {
        return Err(format!(
            "{flag} takes a real clock time; {clock} is not one."
        ));
    }
    Err(format!(
        "{flag} takes a time (2026-11-04T10:00 in the calendar's zone, or with an offset like 2026-11-04T10:00-05:00) or, for all-day, a day (2026-11-04)."
    ))
}

/// A day start needs `--all-day` unless the event is all-day already; `--all-day` needs a day.
pub fn check_all_day(start: When, all_day: bool, was_all_day: bool) -> Result<(), String> {
    match start {
        When::Time(_) if all_day => {
            Err("--all-day takes days: --start 2026-11-05 [--end 2026-11-06].".to_owned())
        }
        When::Day(_) if !all_day && !was_all_day => {
            Err("--start is a day: add --all-day, or give a time (2026-11-05T10:00).".to_owned())
        }
        _ => Ok(()),
    }
}

/// Minutes in `30m`, `1h`, `1h30m` or `90`.
pub fn duration(value: &str) -> Result<i64, String> {
    let text = value.trim().to_ascii_lowercase();
    let number = |part: &str| -> Option<i64> {
        (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let (hours, rest) = match text.split_once('h') {
        Some((hours, rest)) => (number(hours), rest.trim_start()),
        None => (Some(0), text.as_str()),
    };
    let minutes = if rest.is_empty() {
        Some(0)
    } else {
        number(rest.strip_suffix('m').unwrap_or(rest))
    };
    hours
        .zip(minutes)
        .and_then(|(h, m)| h.checked_mul(60)?.checked_add(m))
        .filter(|&all| all > 0 && all <= 24 * 60)
        .ok_or_else(|| "--duration takes a length like 30m, 1h or 1h30m.".to_owned())
}

/// An RRULE (also RDATE or EXDATE), with or without its `RRULE:`.
pub fn recurrence(value: &str) -> Result<String, String> {
    let rule = value.trim();
    let kinds = ["RRULE", "RDATE", "EXDATE"];
    let prefixed = rule.split_once(':').is_some_and(|(head, _)| {
        let name = head.split(';').next().unwrap_or_default();
        kinds.iter().any(|kind| name.eq_ignore_ascii_case(kind))
    });
    let rule = if prefixed {
        rule.to_owned()
    } else {
        format!("RRULE:{rule}")
    };
    let whole = rule
        .split_once(':')
        .is_some_and(|(head, rest)| !head.contains(char::is_whitespace) && !rest.is_empty())
        && !rule
            .split_once(':')
            .is_some_and(|(_, rest)| rest.contains(char::is_whitespace));
    whole
        .then_some(rule)
        .ok_or_else(|| "--repeat takes an RRULE, e.g. FREQ=WEEKLY;BYDAY=MO,WE;COUNT=10.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_in_the_zone_of_the_calendar() {
        let york = zone("America/New_York");
        let ms = |text| time_instant(text, &york, false).map(iso);
        assert_eq!(
            ms("2026-11-04T10:00").as_deref(),
            Some("2026-11-04T15:00:00.000Z")
        );
        assert_eq!(
            ms("2026-11-04T10:00+01:00").as_deref(),
            Some("2026-11-04T09:00:00.000Z")
        );
        // The clock skips this one.
        assert_eq!(ms("2026-03-08T02:30"), None);
        assert_eq!(
            window("2026-03-08T02:30", &york, false).as_deref(),
            Some("2026-03-08T07:00:00.000Z")
        );
        assert_eq!(
            window("2026-11-04", &york, true).as_deref(),
            Some("2026-11-05T00:00:00-05:00")
        );
        assert!(event_time("2026-02-30", &york, "--start").is_err());
        assert!(event_time("2026-02-03T25:00", &york, "--start").is_err());
        assert_eq!(duration("1h30m"), Ok(90));
        assert_eq!(duration("45"), Ok(45));
        assert!(duration("25h").is_err() && duration("h").is_err());
        assert_eq!(recurrence("FREQ=DAILY").as_deref(), Ok("RRULE:FREQ=DAILY"));
        assert!(recurrence("FREQ=DAILY\nX:1").is_err());
    }
}
