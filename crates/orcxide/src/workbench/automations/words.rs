// The words for a schedule, the next run and the last run follow Orca (https://github.com/stablyai/orca),
// commit 7873f6ff7:
//   src/renderer/src/components/automations/details/automation-schedule-label.ts
//   src/renderer/src/components/automations/details/automation-when-label.ts
//   src/renderer/src/components/automations/listing/automation-list-last-run.ts
//   src/renderer/src/components/automations/automation-page-parts.tsx
//   src/shared/automations/scheduling/automation-schedules.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the pages of the automations say about when something runs.

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::super::bot_automations::{Cadence, said_by};
use crate::automations::{Automation, Schedule};
use crate::i18n::{Language, language, tr, trf};

/// The days of the week, Sunday being 0.
pub(super) const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// A time of day as the clock of the language writes it.
pub(super) fn clock(hour: i8, minute: i8) -> String {
    let twelve = match hour % 12 {
        0 => 12,
        other => other,
    };
    let afternoon = hour >= 12;
    match language() {
        Language::English => {
            let period = if afternoon { "PM" } else { "AM" };
            format!("{twelve}:{minute:02} {period}")
        }
        Language::Japanese | Language::Spanish => format!("{hour}:{minute:02}"),
        Language::Korean => {
            let period = if afternoon { "오후" } else { "오전" };
            format!("{period} {twelve}:{minute:02}")
        }
        Language::TraditionalChinese => {
            let period = if afternoon { "下午" } else { "上午" };
            format!("{period}{twelve}:{minute:02}")
        }
        _ => format!("{hour:02}:{minute:02}"),
    }
}

/// What a schedule of five fields says in words; one that has none is written as it is.
pub(super) fn schedule(cron: &str) -> String {
    if Schedule::parse(cron).is_err() {
        return tr("Invalid schedule").to_owned();
    }
    let (cadence, day, time, minute) = said_by(cron);
    let time = || {
        let (hour, minute) = time.split_once(':').unwrap_or_default();
        clock(hour.parse().unwrap_or(0), minute.parse().unwrap_or(0))
    };
    match cadence {
        Cadence::Hourly => trf(
            "Hourly at :{}",
            &[&format!("{:02}", minute.parse::<u8>().unwrap_or(0))],
        ),
        Cadence::Daily => trf("Daily at {}", &[&time()]),
        Cadence::Weekdays => trf("Weekdays at {}", &[&time()]),
        Cadence::Weekly => trf("{}s at {}", &[tr(DAYS[day]), &time()]),
        Cadence::Custom => cron.trim().to_owned(),
    }
}

/// How often it runs: its schedule, or the event that starts it.
pub(super) fn cadence(automation: &Automation) -> String {
    automation.on.map_or_else(
        || schedule(&automation.schedule),
        |on| tr(on.words()).to_owned(),
    )
}

/// How far `at` is from `now`, as short as it can be said: "in 5m", "8h ago".
pub(in crate::workbench) fn relative(at: i64, now: i64) -> String {
    let past = at < now;
    let seconds = at.abs_diff(now);
    if seconds < 60 {
        return tr("now").to_owned();
    }
    let minutes = (seconds + 30) / 60;
    let hours = (seconds + 1800) / 3600;
    let (count, words) = if minutes < 60 {
        (minutes, if past { "{}m ago" } else { "in {}m" })
    } else if hours < 24 {
        (hours, if past { "{}h ago" } else { "in {}h" })
    } else {
        (
            (seconds + 43_200) / 86_400,
            if past { "{}d ago" } else { "in {}d" },
        )
    };
    trf(words, &[&count.to_string()])
}

/// A date with its time of day, by the clock of this computer.
pub(super) fn date_time(at: i64) -> String {
    Timestamp::from_second(at).map_or_default(|at| {
        let at = TimeZone::system().to_datetime(at);
        let time = clock(at.hour(), at.minute());
        match language() {
            Language::English => format!("{} {time}", at.strftime("%b %-d,")),
            _ => format!("{} {time}", at.strftime("%-m/%-d")),
        }
    })
}

/// What "Next run" says, and the date behind it.
pub(super) fn next_run(automation: &Automation, now: i64) -> (String, Option<String>) {
    if automation.paused {
        return (tr("Paused").to_owned(), None);
    }
    if automation.on.is_some() {
        return (tr("Runs on events").to_owned(), None);
    }
    let zone = automation
        .options
        .zone()
        .unwrap_or_else(|_| TimeZone::system());
    let next = Schedule::parse(&automation.schedule)
        .ok()
        .and_then(|schedule| schedule.next(now, &zone));
    next.map_or_else(
        || (never().to_owned(), None),
        |at| (relative(at, now), Some(date_time(at))),
    )
}

/// "Never" of a run that did not happen; the same English word elsewhere is about something that is not to be done.
pub(super) fn never() -> &'static str {
    match tr("Never ran") {
        "Never ran" => "Never",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{relative, schedule};

    #[test]
    fn a_schedule_and_a_distance_in_time_are_said_in_words() {
        assert_eq!(schedule("5 * * * *"), "Hourly at :05");
        assert_eq!(schedule("0 9 * * *"), "Daily at 9:00 AM");
        assert_eq!(schedule("30 16 * * 1-5"), "Weekdays at 4:30 PM");
        assert_eq!(schedule("0 0 * * 4"), "Thursdays at 12:00 AM");
        assert_eq!(schedule("*/5 * * * *"), "*/5 * * * *");
        assert_eq!(schedule("every day"), "Invalid schedule");
        assert_eq!(relative(100, 90), "now");
        assert_eq!(relative(1_000 + 300, 1_000), "in 5m");
        assert_eq!(relative(1_000, 1_000 + 2 * 3_600), "2h ago");
        assert_eq!(relative(3 * 86_400, 0), "in 3d");
    }
}
