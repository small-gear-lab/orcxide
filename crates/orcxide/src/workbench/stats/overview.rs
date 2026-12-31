// The days, the mix of tokens and the providers of the Overview are ported from Orca
// (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/stats/UsageOverviewPane.tsx
//   src/renderer/src/components/stats/usage-overview-sections.tsx
//   src/renderer/src/components/stats/usage-overview-daily-series.ts
//   src/renderer/src/components/stats/usage-overview-model.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the Overview shows below its four figures.

use std::collections::BTreeMap;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::Date;
use orcxide_core::usage_history::{Range, Report, Source, Tokens};

use super::SOURCES;
use super::view::{button, money, section, tokens};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// How many days the grid shows, and how many of them are in a row.
const DAYS: i32 = 42;
const IN_A_ROW: usize = 21;

const fn name(source: Source) -> &'static str {
    match source {
        Source::Claude => "Claude",
        Source::Codex => "Codex",
        Source::OpenCode => "OpenCode",
        Source::Muse => "Muse",
    }
}

/// All tokens of a day. Claude counts what it read from the cache beside its input, the others inside it.
const fn whole(source: Source, t: &Tokens) -> u64 {
    match source {
        Source::Claude => t.input + t.output + t.cache_read + t.cache_write,
        Source::Codex | Source::OpenCode | Source::Muse => t.total,
    }
}

/// The new input, the output and the cached tokens, none counted twice.
pub(super) fn mix(reports: &[(Source, &Report)]) -> [u64; 3] {
    reports
        .iter()
        .fold([0; 3], |[fresh, output, cached], (source, report)| {
            let t = &report.summary.tokens;
            let (new, kept) = match source {
                Source::Claude => (t.input, t.cache_read + t.cache_write),
                Source::Codex | Source::OpenCode | Source::Muse => {
                    (t.input.saturating_sub(t.cache_read), t.cache_read)
                }
            };
            [fresh + new, output + t.output, cached + kept]
        })
}

/// How strongly a day is drawn, from 0 for nothing to 4.
pub(super) fn intensity(total: u64, most: u64) -> usize {
    if total == 0 || most == 0 {
        return 0;
    }
    let quarters = (u128::from(total) * 4).div_ceil(u128::from(most));
    usize::try_from(quarters).map_or(4, |q| q.min(4))
}

/// The last days up to `today` with their tokens; none for a day before what was read.
pub(super) fn recent(
    daily: &BTreeMap<Date, u64>,
    range: Range,
    today: Date,
) -> Vec<(Date, Option<u64>)> {
    let read = match range {
        Range::Week => 7,
        Range::Month => 30,
        Range::Quarter => 90,
        Range::All => DAYS,
    };
    (0..DAYS)
        .rev()
        .filter_map(|back| {
            let day = today.checked_sub(jiff::Span::new().days(back)).ok()?;
            let total = daily.get(&day).copied();
            Some((day, total.or_else(|| (back < read).then_some(0))))
        })
        .collect()
}

fn strength(level: usize, cx: &Context<Workbench>) -> Hsla {
    let muted = cx.theme().muted_foreground;
    match level {
        0 => cx.theme().muted,
        1 => muted.opacity(0.25),
        2 => muted.opacity(0.45),
        3 => muted.opacity(0.7),
        _ => cx.theme().foreground.opacity(0.75),
    }
}

fn day_said(day: Date) -> String {
    crate::dates::day(day.at(0, 0, 0, 0))
}

fn grid(reports: &[(Source, &Report)], range: Range, cx: &Context<Workbench>) -> Div {
    let mut daily = BTreeMap::new();
    for (source, report) in reports {
        for (day, t) in &report.days {
            *daily.entry(*day).or_insert(0) += whole(*source, t);
        }
    }
    let most = daily.values().copied().max().unwrap_or(0);
    let best = daily.iter().max_by_key(|(_, total)| **total);
    let days = recent(&daily, range, jiff::ZonedDateTime::now().date());
    let cell = |at: usize, (day, total): &(Date, Option<u64>)| {
        let said = total.map_or_else(
            || trf("Usage data is unavailable for {}.", &[&day.to_string()]),
            |total| trf("{}: {} tokens", &[&day.to_string(), &total.to_string()]),
        );
        let fill = total.map(|total| strength(intensity(total, most), cx));
        div()
            .id(("usage-day", at))
            .debug_selector(move || format!("usage-day-{at}"))
            .flex_1()
            .h_3()
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .when_some(fill, Styled::bg)
            .when(fill.is_none(), Styled::border_dashed)
            .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
    };
    let mut cells = days.iter().enumerate().map(|(at, day)| cell(at, day));
    let rows: Vec<Div> = (0..days.len().div_ceil(IN_A_ROW))
        .map(|_| div().flex().gap_1().children(cells.by_ref().take(IN_A_ROW)))
        .collect();
    let muted = cx.theme().muted_foreground;
    let ends = |at: Option<&(Date, Option<u64>)>| at.map(|(day, _)| day_said(*day));
    let best = best
        .filter(|(_, total)| **total > 0)
        .map(|(day, _)| format!("{} {}", tr("Best:"), day_said(*day)));
    section(
        tr("Daily intensity").to_owned(),
        tr("Recent combined Claude, Codex, OpenCode, and Muse token activity.").to_owned(),
        cx,
    )
    .children(best.map(|best| div().text_xs().child(best)))
    .child(div().flex().flex_col().gap_1().children(rows))
    .child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(muted)
            .children(ends(days.first()))
            .child(tr("Less"))
            .child(
                div().flex().gap_1().children(
                    (0..5).map(|level| div().size_2().rounded_xs().bg(strength(level, cx))),
                ),
            )
            .child(tr("More"))
            .children(ends(days.last())),
    )
}

fn token_mix(reports: &[(Source, &Report)], cx: &Context<Workbench>) -> Div {
    let [fresh, output, cached] = mix(reports);
    let total = fresh + output + cached;
    let parts = [
        ("New input", fresh, cx.theme().foreground),
        ("Output", output, cx.theme().muted_foreground),
        ("Cache", cached, cx.theme().border),
    ];
    let reasoning: u64 = reports
        .iter()
        .map(|(_, r)| r.summary.tokens.reasoning)
        .sum();
    #[expect(clippy::cast_precision_loss, reason = "a width on the screen")]
    let width = |value: u64| relative(value as f32 / total.max(1) as f32);
    let bar = div()
        .flex()
        .h_3()
        .rounded_full()
        .overflow_hidden()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .children(
            parts
                .iter()
                .filter(|(_, value, _)| *value > 0)
                .map(|&(_, value, color)| div().h_full().w(width(value)).bg(color)),
        );
    let legend = parts.map(|(label, value, color)| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().size_2().rounded_full().bg(color))
            .child(format!("{}: {}", tr(label), tokens(value)))
    });
    section(
        tr("Token mix").to_owned(),
        tr("Combined input, output, and cache tokens across enabled providers.").to_owned(),
        cx,
    )
    .debug_selector(|| "usage-token-mix".to_owned())
    .children((reasoning > 0).then(|| {
        div()
            .text_xs()
            .child(format!("{} {}", tokens(reasoning), tr("reasoning")))
    }))
    .child(bar)
    .child(
        div()
            .flex()
            .flex_wrap()
            .gap_4()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(legend),
    )
}

impl Workbench {
    /// The days, the mix of tokens and the providers, of the providers that are tracked.
    pub(super) fn overview_details(
        &self,
        reports: &[(Source, &Report)],
        cx: &Context<Self>,
    ) -> Vec<Div> {
        let mut shown = Vec::new();
        if reports.iter().any(|(_, r)| r.summary.turns > 0) {
            shown.push(grid(reports, self.stats.range, cx));
            shown.push(token_mix(reports, cx));
        }
        let total: u64 = reports.iter().map(|(_, r)| r.summary.tokens.total).sum();
        let enabled = SOURCES.iter().filter(|&&s| self.tracked(s)).count();
        let with_data = reports.iter().filter(|(_, r)| r.summary.turns > 0).count();
        let sessions: usize = reports.iter().map(|(_, r)| r.summary.sessions).sum();
        let counts = trf(
            "{} enabled - {} with data",
            &[&enabled.to_string(), &with_data.to_string()],
        );
        let sessions = trf("{} sessions", &[&sessions.to_string()]);
        let rows = SOURCES.map(|source| {
            let report = reports.iter().find(|(s, _)| *s == source).map(|(_, r)| *r);
            self.provider_row(source, report, total, cx)
        });
        shown.push(
            section(
                tr("Providers").to_owned(),
                format!("{counts} · {sessions}"),
                cx,
            )
            .children(rows),
        );
        shown
    }

    fn provider_row(
        &self,
        source: Source,
        report: Option<&Report>,
        total: u64,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let on = self.tracked(source);
        let status = if !on {
            tr("Off")
        } else if report.is_none() {
            tr("Scanning")
        } else {
            tr("Enabled")
        };
        let first = |rows: &[orcxide_core::usage_history::Row]| {
            rows.first()
                .map(|row| row.label.clone())
                .filter(|l| !l.is_empty())
        };
        let model = report.and_then(|r| first(&r.models));
        let mut about = model.unwrap_or_else(|| tr("No model yet").to_owned());
        if let Some(project) = report.and_then(|r| first(&r.projects)) {
            about = format!("{about} - {project}");
        }
        let used = report.map_or(0, |r| r.summary.tokens.total);
        let (sessions, turns) = report.map_or((0, 0), |r| (r.summary.sessions, r.summary.turns));
        let activity = if source == Source::Claude {
            trf("{} turns", &[&turns.to_string()])
        } else {
            trf("{} events", &[&turns.to_string()])
        };
        let figures = [
            trf("{} tokens", &[&tokens(used)]),
            format!(
                "{} - {activity}",
                trf("{} sessions", &[&sessions.to_string()])
            ),
            money(report.and_then(|r| r.summary.cost)),
        ];
        #[expect(clippy::cast_precision_loss, reason = "a width on the screen")]
        let share = used as f32 / total.max(1) as f32;
        let share = if used > 0 { share.max(0.02) } else { 0. };
        let (id, enable) = match source {
            Source::Claude => ("provider-claude", "enable-claude"),
            Source::Codex => ("provider-codex", "enable-codex"),
            Source::OpenCode => ("provider-opencode", "enable-opencode"),
            Source::Muse => ("provider-muse", "enable-muse"),
        };
        div()
            .debug_selector(move || id.to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(name(source)))
                    .child(div().text_xs().text_color(muted).child(status))
                    .child(div().flex_1())
                    .when(!on, |line| {
                        line.child(button(enable, "Enable", cx).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.track_usage(source, true, window, cx);
                            },
                        )))
                    }),
            )
            .child(div().text_xs().text_color(muted).truncate().child(about))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .children(figures),
            )
            .child(
                div().h_1p5().rounded_full().bg(cx.theme().muted).child(
                    div()
                        .h_full()
                        .w(relative(share))
                        .rounded_full()
                        .bg(cx.theme().foreground.opacity(0.75)),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use jiff::civil::date;
    use orcxide_core::usage_history::Range;

    use super::{intensity, recent};

    #[test]
    fn a_day_is_drawn_by_its_quarter_of_the_most() {
        let levels = [0, 1, 25, 26, 50, 51, 75, 76, 100].map(|t| intensity(t, 100));
        assert_eq!(levels, [0, 1, 1, 2, 2, 3, 3, 4, 4]);
    }

    #[test]
    fn days_before_what_was_read_say_nothing() {
        let today = date(2026, 3, 10);
        let daily = BTreeMap::from([(today, 5)]);
        let days = recent(&daily, Range::Week, today);
        assert_eq!(days.len(), 42);
        assert_eq!(days[41], (today, Some(5)));
        assert_eq!(days[35].1, Some(0));
        assert_eq!(days[34].1, None);
    }
}
