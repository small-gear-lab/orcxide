// How the columns of a board and the time line of a roadmap are worked out follows Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/github/projects/project-board-columns.ts
//   src/shared/github/projects/project-roadmap-timeline.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The columns of a board view of a project, and where the items of a roadmap view stand in time.

use std::collections::HashSet;

use jiff::ToSpan as _;
use jiff::civil::{Date, date};

use super::projects::{Field, Row, View, sorted};
use crate::i18n::trf;

/// A column of a board.
#[derive(Debug, Clone, PartialEq)]
pub struct Column<'a> {
    pub label: String,
    /// The color of the choice, as GitHub names it.
    pub color: Option<String>,
    /// What a card that is dropped here is given: nothing takes the value away. None where it cannot be dropped.
    pub drop: Option<String>,
    pub rows: Vec<&'a Row>,
}

fn is_select(field: &Field) -> bool {
    matches!(field.data_type.as_str(), "SINGLE_SELECT" | "ITERATION")
}

/// The field whose choices are the columns: what the view says, or its Status, or its first single select.
pub fn column_field(view: &View) -> Option<&Field> {
    let selects = || {
        view.fields
            .iter()
            .filter(|f| f.data_type == "SINGLE_SELECT")
    };
    view.column
        .as_ref()
        .filter(|field| is_select(field))
        .or_else(|| selects().find(|field| field.name.eq_ignore_ascii_case("status")))
        .or_else(|| selects().next())
}

/// A column for each choice, also the empty ones, then for choices that are gone, then for what has none.
pub fn columns<'a>(view: &View, field: &Field, rows: &'a [Row]) -> Vec<Column<'a>> {
    let rows = sorted(view, rows);
    let chosen = |row: &Row| row.cell(field).and_then(|cell| cell.choice.clone());
    let of = |choice: Option<&str>| -> Vec<&'a Row> {
        rows.iter()
            .copied()
            .filter(|row| chosen(row).as_deref() == choice)
            .collect()
    };
    let mut columns: Vec<Column> = field
        .choices
        .iter()
        .map(|(id, name)| Column {
            label: name.clone(),
            color: field.colors.get(id).cloned(),
            drop: Some(id.clone()),
            rows: of(Some(id)),
        })
        .collect();
    let mut known: HashSet<String> = field.choices.iter().map(|(id, _)| id.clone()).collect();
    for row in &rows {
        let Some(cell) = row.cell(field) else {
            continue;
        };
        let Some(id) = &cell.choice else {
            continue;
        };
        if known.insert(id.clone()) {
            columns.push(Column {
                label: cell.text.clone(),
                color: None,
                drop: None,
                rows: of(Some(id)),
            });
        }
    }
    columns.push(Column {
        label: trf("No {}", &[&field.name]),
        color: None,
        drop: Some(String::new()),
        rows: of(None),
    });
    columns
}

/// The fields that place the items of a roadmap in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<'a> {
    Range(&'a Field, &'a Field),
    Point(&'a Field),
    Iteration(&'a Field),
}

impl Source<'_> {
    pub fn names(&self) -> String {
        match self {
            Self::Range(start, end) => format!("{} → {}", start.name, end.name),
            Self::Point(field) | Self::Iteration(field) => field.name.clone(),
        }
    }
}

fn says(name: &str, words: &[&str]) -> bool {
    let name = name.to_lowercase().replace(['-', ' '], "");
    words.iter().any(|word| name.contains(word))
}

/// The date fields of the view, a start and a target by their names; else the iteration; else the one date.
pub fn source(view: &View) -> Option<Source<'_>> {
    let mut seen = HashSet::new();
    let fields: Vec<&Field> = view
        .fields
        .iter()
        .chain(view.sort.iter().map(|(field, _)| field))
        .chain(view.group.iter())
        .filter(|field| seen.insert(field.id.as_str()))
        .collect();
    let dates: Vec<&Field> = fields
        .iter()
        .copied()
        .filter(|field| field.data_type == "DATE")
        .collect();
    let start = dates
        .iter()
        .copied()
        .find(|f| says(&f.name, &["start", "kickoff", "begin"]));
    let not_start = |f: &&Field| start.is_none_or(|start| start.id != f.id);
    let target = dates.iter().copied().filter(not_start).find(|f| {
        let words = [
            "target", "end", "due", "finish", "complet", "deadline", "ship",
        ];
        says(&f.name, &words)
    });
    let other = |one: &Field| dates.iter().copied().find(|f| f.id != one.id);
    let range = match (start, target) {
        (Some(start), Some(target)) => Some((start, target)),
        (Some(start), None) => other(start).map(|end| (start, end)),
        (None, Some(target)) => other(target).map(|start| (start, target)),
        (None, None) => None,
    };
    // Unusual or translated names keep the order of the view.
    let range = range.or_else(|| Some((*dates.first()?, *dates.get(1)?)));
    if let Some((start, end)) = range {
        return Some(Source::Range(start, end));
    }
    let iteration = fields.iter().copied().find(|f| f.data_type == "ITERATION");
    iteration
        .map(Source::Iteration)
        .or_else(|| dates.first().copied().map(Source::Point))
}

/// Where an item stands in time; `end` is the day after its last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: Date,
    pub end: Date,
    /// Only one date is known.
    pub point: bool,
}

/// The date of `YYYY-MM-DD`, also at the start of a time.
fn parse(text: &str) -> Option<Date> {
    text.get(..10)?.parse().ok()
}

fn after(start: Date, days: i32) -> Date {
    start.checked_add(days.days()).unwrap_or(Date::MAX)
}

pub fn span(row: &Row, source: &Source) -> Option<Span> {
    let date_of = |field: &Field| parse(&row.cell(field)?.text);
    let point = |start: Date| Span {
        start,
        end: after(start, 1),
        point: true,
    };
    match source {
        Source::Iteration(field) => {
            let (start, days) = row.cell(field)?.iteration.as_ref()?;
            let start = parse(start)?;
            let days = i32::try_from(*days).unwrap_or(1).clamp(1, 36_600);
            Some(Span {
                start,
                end: after(start, days),
                point: false,
            })
        }
        Source::Point(field) => date_of(field).map(point),
        Source::Range(start, end) => match (date_of(start), date_of(end)) {
            // Dates the wrong way round still have a bar.
            (Some(a), Some(b)) => Some(Span {
                start: a.min(b),
                end: after(a.max(b), 1),
                point: false,
            }),
            (a, b) => a.or(b).map(point),
        },
    }
}

/// How wide one column of the time line is in months.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Zoom {
    #[default]
    Month,
    Quarter,
    Year,
}

impl Zoom {
    pub const ALL: [Self; 3] = [Self::Month, Self::Quarter, Self::Year];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Month => "Month",
            Self::Quarter => "Quarter",
            Self::Year => "Year",
        }
    }

    pub fn named(name: &str) -> Self {
        let found = Self::ALL.into_iter().find(|zoom| zoom.name() == name);
        found.unwrap_or_default()
    }

    const fn months(self) -> i32 {
        match self {
            Self::Month => 1,
            Self::Quarter => 3,
            Self::Year => 12,
        }
    }

    const fn fewest(self) -> i32 {
        match self {
            Self::Month => 6,
            Self::Quarter => 4,
            Self::Year => 3,
        }
    }

    pub const fn width(self) -> f32 {
        match self {
            Self::Month => 148.,
            Self::Quarter => 128.,
            Self::Year => 160.,
        }
    }

    fn unit(self, at: Date) -> i32 {
        (i32::from(at.year()) * 12 + i32::from(at.month()) - 1).div_euclid(self.months())
    }

    fn start(self, unit: i32) -> Date {
        let months = unit * self.months();
        let year = i16::try_from(months.div_euclid(12).clamp(-9999, 9999)).unwrap_or_default();
        let month = i8::try_from(months.rem_euclid(12) + 1).unwrap_or(1);
        date(year, month, 1)
    }
}

/// A mistyped year would make a grid without end.
const MOST: i32 = 480;

/// The first days of the columns that hold the spans and today with one to spare at each side, and the day after
/// the last.
pub fn ticks(spans: &[Span], zoom: Zoom, today: Date) -> Vec<Date> {
    let earliest = spans.iter().map(|s| s.start).fold(today, Date::min);
    let latest = spans.iter().map(|s| s.end).fold(today, Date::max);
    let mut first = zoom.unit(earliest) - 1;
    let before_end = latest.yesterday().unwrap_or(latest).max(today);
    let mut past = zoom.unit(before_end) + 2;
    past = past.max(first + zoom.fewest());
    if past - first > MOST {
        first = (zoom.unit(today) - MOST / 2).max(first).min(past - MOST);
        past = first + MOST;
    }
    (first..=past).map(|unit| zoom.start(unit)).collect()
}

fn days(from: Date, to: Date) -> f32 {
    let days = from.until(to).map_or(0, |span| span.get_days());
    f32::from(i16::try_from(days).unwrap_or(i16::MAX))
}

/// How far from the left a day stands, by its place within its column.
pub fn offset(at: Date, ticks: &[Date], width: f32) -> f32 {
    let last = ticks.len().saturating_sub(1);
    let place = ticks.partition_point(|tick| *tick <= at);
    if place == 0 {
        return 0.;
    }
    let index = f32::from(u16::try_from(place - 1).unwrap_or(u16::MAX));
    if place > last {
        return f32::from(u16::try_from(last).unwrap_or(u16::MAX)) * width;
    }
    let (start, end) = (ticks[place - 1], ticks[place]);
    (days(start, at) / days(start, end)).mul_add(width, index * width)
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::{Span, Zoom, offset, ticks};

    #[::core::prelude::v1::test]
    fn the_time_line_holds_the_items_and_today_with_a_column_to_spare() {
        let today = date(2026, 3, 15);
        let span = Span {
            start: date(2026, 1, 10),
            end: date(2026, 2, 1),
            point: false,
        };
        let months = ticks(&[span], Zoom::Month, today);
        assert_eq!(months.first(), Some(&date(2025, 12, 1)));
        // Six columns at least: December to May.
        assert_eq!(months.last(), Some(&date(2026, 6, 1)));
        assert!((offset(date(2025, 12, 1), &months, 100.) - 0.).abs() < 0.01);
        assert!((offset(date(2026, 1, 1), &months, 100.) - 100.).abs() < 0.01);
        assert!((offset(date(2030, 1, 1), &months, 100.) - 600.).abs() < 0.01);
        let years = ticks(&[], Zoom::Year, today);
        assert_eq!(years.len(), 4);
        assert_eq!(years[0], date(2025, 1, 1));
    }
}
