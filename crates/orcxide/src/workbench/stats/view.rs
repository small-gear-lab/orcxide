//! What the page shows.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028), from the files the module above names.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::agent_stats::Totals;
use orcxide_core::rate_limits::Status;
use orcxide_core::usage_history::{Range, Report, Row, Scope, SessionRow, Source, Tokens};

use super::{SOURCES, Tab};
use crate::i18n::{dollars, number, tr, trf};
use crate::workbench::Workbench;
use crate::workbench::rates::Provider;
use crate::workbench::settings::segments_of;

/// A count of tokens: `999`, `12.3k`, `4.0M`, `1.2B`.
#[expect(clippy::cast_precision_loss, reason = "shown with one decimal")]
pub(super) fn tokens(value: u64) -> String {
    let value_f = value as f64;
    if value < 1_000 {
        value.to_string()
    } else if value < 999_950 {
        format!("{}k", number(value_f / 1e3, 1))
    } else if value < 999_950_000 {
        format!("{}M", number(value_f / 1e6, 1))
    } else {
        format!("{}B", number(value_f / 1e9, 1))
    }
}

pub(super) fn money(value: Option<f64>) -> String {
    value.map_or_else(
        || tr("n/a").to_owned(),
        |v| dollars(v, if v < 0.01 { 4 } else { 2 }),
    )
}

#[expect(clippy::cast_precision_loss, reason = "shown as a whole percentage")]
fn share(part: u64, whole: u64) -> String {
    if whole == 0 {
        return tr("n/a").to_owned();
    }
    format!("{:.0}%", part as f64 * 100.0 / whole as f64)
}

fn known_label(label: &str, unknown: &'static str) -> String {
    match label {
        "" | "Unknown location" => tr(unknown).to_owned(),
        _ => label.to_owned(),
    }
}

fn card(label: String, value: String, cx: &Context<Workbench>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w(px(168.))
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
}

fn cards(cards: Vec<(&'static str, String)>, cx: &Context<Workbench>) -> Div {
    let cards = cards.into_iter();
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .children(cards.map(|(label, value)| card(tr(label).to_owned(), value, cx)))
}

pub(super) fn section(title: String, said: String, cx: &Context<Workbench>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(said),
        )
}

pub(super) fn button(
    id: &'static str,
    label: &'static str,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex_none()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .hover(|button| button.bg(cx.theme().secondary))
        .child(tr(label))
}

type Part = (&'static str, fn(&Tokens) -> u64);

const PARTS: [Part; 4] = [
    ("Input", |t| t.input),
    ("Output", |t| t.output),
    ("Cache read", |t| t.cache_read),
    ("Cache write", |t| t.cache_write),
];

/// The last ten days with usage, each bar made of the parts of its tokens. A part says its count under the pointer
/// and is left out with a press on its name, as in Orca
/// (`src/renderer/src/components/stats/UsageDailyTokenChart.tsx`, commit e00f8a7b6).
#[expect(clippy::cast_precision_loss, reason = "heights of bars")]
fn chart(
    source: Source,
    report: &Report,
    hidden: &BTreeSet<(Source, usize)>,
    cx: &Context<Workbench>,
) -> Div {
    let colors = [
        cx.theme().chart_1,
        cx.theme().chart_2,
        cx.theme().chart_3,
        cx.theme().chart_4,
    ];
    let names = PARTS.map(|(name, _)| name);
    let names = match source {
        Source::Claude => names.to_vec(),
        // The others have no writing to the cache, and call what they read from it cached input.
        Source::Codex | Source::OpenCode | Source::Muse => {
            vec![names[0], names[1], "Cached input"]
        }
    };
    let shown: Vec<bool> = (0..names.len())
        .map(|at| !hidden.contains(&(source, at)))
        .collect();
    // Codex's input holds what was cached, so that the two are shown apart.
    let parts = |t: &Tokens| -> Vec<u64> {
        let mut values = PARTS.map(|(_, part)| part(t));
        if source != Source::Claude {
            values[0] = t.input.saturating_sub(t.cache_read);
        }
        values
            .into_iter()
            .zip(&shown)
            .map(|(value, &on)| if on { value } else { 0 })
            .collect()
    };
    let days = &report.days[report.days.len().saturating_sub(10)..];
    let most = days.iter().map(|(_, t)| parts(t).iter().sum::<u64>()).max();
    let most = most.unwrap_or_default().max(1) as f32;
    let bars = days.iter().enumerate().map(|(at, (day, t))| {
        let values = parts(t);
        let segments = values
            .iter()
            .enumerate()
            .filter(|(_, value)| **value > 0)
            .rev()
            .map(|(part, &value)| {
                let said = format!("{day}\n{}: {value} {}", tr(names[part]), tr("tokens"));
                div()
                    .id(("usage-part", at * PARTS.len() + part))
                    .w_full()
                    .h(px(value as f32 / most * 120.))
                    .bg(colors[part])
                    .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
            });
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_end()
            .items_center()
            .gap_1()
            .text_xs()
            .child(tokens(values.iter().sum()))
            .child(div().w_full().max_w(px(40.)).children(segments))
            .child(format!("{:02}/{:02}", day.month(), day.day()))
    });
    let legend = names
        .iter()
        .zip(colors)
        .enumerate()
        .map(|(at, (&name, color))| {
            div()
                .id(("usage-series", at))
                .debug_selector(move || format!("usage-series-{at}"))
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|chip| chip.bg(cx.theme().muted))
                .when(!shown[at], |chip| chip.opacity(0.4))
                .child(div().size_2().bg(color))
                .child(tr(name))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_series(source, at, cx)))
        });
    let said = tr(match source {
        Source::Claude => "Input, output, cache read, and cache write totals by day.",
        Source::Codex | Source::OpenCode | Source::Muse => {
            "Input, cached input, and output totals by day."
        }
    });
    section(tr("Daily usage").to_owned(), said.to_owned(), cx)
        .child(div().flex().items_end().gap_2().h(px(164.)).children(bars))
        .child(div().flex().gap_3().text_xs().children(legend))
}

fn counted(count: usize, one: &'static str, many: &'static str) -> String {
    trf(if count == 1 { one } else { many }, &[&count.to_string()])
}

fn breakdown(
    source: Source,
    title: &'static str,
    top: (&'static str, Option<String>),
    rows: &[Row],
    cx: &Context<Workbench>,
) -> Div {
    let said = top.1.unwrap_or_else(|| tr("n/a").to_owned());
    let lines = rows.iter().take(5).map(|row| {
        let turns = match source {
            Source::Claude => counted(row.turns, "{} turn", "{} turns"),
            Source::Codex | Source::OpenCode | Source::Muse => {
                counted(row.turns, "{} event", "{} events")
            }
        };
        let mut counts = format!(
            "{} • {turns}",
            counted(row.sessions, "{} session", "{} sessions")
        );
        if let Some(cost) = row.cost {
            counts = format!("{counts} • {}", money(Some(cost)));
        }
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(known_label(&row.label, "Unknown location"))
                    .child(tokens(row.tokens.total)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(counts),
            )
    });
    section(tr(title).to_owned(), format!("{} {said}", tr(top.0)), cx).children(lines)
}

fn session_line(cells: [String; 7]) -> Div {
    let widths = [96., 150., 150., 56., 64., 64., 64.];
    let cells = cells.into_iter().zip(widths);
    div()
        .flex()
        .gap_2()
        .children(cells.map(|(cell, width)| div().w(px(width)).flex_none().truncate().child(cell)))
}

fn recent(source: Source, sessions: &[SessionRow], cx: &Context<Workbench>) -> Div {
    let activity = match source {
        Source::Claude => "Turns",
        Source::Codex | Source::OpenCode | Source::Muse => "Events",
    };
    let trailing = match source {
        Source::Claude => "Cache",
        Source::Codex | Source::OpenCode | Source::Muse => "Total",
    };
    let headings = [
        "Last active",
        "Project",
        "Model",
        activity,
        "Input",
        "Output",
        trailing,
    ]
    .map(|h| tr(h).to_owned());
    let lines = sessions.iter().map(|s| {
        let last = jiff::Timestamp::from_second(s.last_active).unwrap_or_default();
        let last = jiff::tz::TimeZone::system().to_datetime(last);
        let project = match s.project.as_str() {
            "" => tr("Multiple locations").to_owned(),
            project => known_label(project, "Unknown location"),
        };
        let model = if s.mixed_models {
            tr("Mixed models").to_owned()
        } else {
            s.model.clone().unwrap_or_else(|| tr("Unknown").to_owned())
        };
        session_line([
            crate::dates::day_time(last),
            project,
            model,
            s.turns.to_string(),
            tokens(s.tokens.input),
            tokens(s.tokens.output),
            tokens(match source {
                Source::Claude => s.tokens.cache_read + s.tokens.cache_write,
                Source::Codex | Source::OpenCode | Source::Muse => s.tokens.total,
            }),
        ])
    });
    section(tr("Recent sessions").to_owned(), String::new(), cx)
        .text_xs()
        .child(session_line(headings).text_color(cx.theme().muted_foreground))
        .children(lines)
}

fn figures(
    source: Source,
    report: &Report,
    hidden: &BTreeSet<(Source, usize)>,
    cx: &Context<Workbench>,
) -> Vec<Div> {
    let s = &report.summary;
    let t = &s.tokens;
    let mut values = vec![
        ("Input tokens", tokens(t.input)),
        ("Output tokens", tokens(t.output)),
    ];
    let note = match source {
        Source::Claude => {
            values.extend([
                ("Cache read", tokens(t.cache_read)),
                ("Cache write", tokens(t.cache_write)),
                (
                    "Cache reuse rate",
                    share(t.cache_read, t.input + t.cache_read),
                ),
                (
                    "Zero-cache-read turns",
                    share(s.turns_without_cache_read as u64, s.turns as u64),
                ),
                ("Sessions / Turns", format!("{} / {}", s.sessions, s.turns)),
            ]);
            "Cache reuse rate is calculated as cache read tokens / (input tokens + cache read tokens)."
        }
        Source::Codex => {
            values.extend([
                ("Cached input", tokens(t.cache_read)),
                ("Reasoning output", tokens(t.reasoning)),
                ("Sessions / Events", format!("{} / {}", s.sessions, s.turns)),
            ]);
            "Reasoning tokens are shown for visibility, but cost is calculated from uncached input, cached input, and output only."
        }
        Source::OpenCode | Source::Muse => {
            values.extend([
                ("Cached input", tokens(t.cache_read)),
                ("Reasoning output", tokens(t.reasoning)),
                ("Sessions / Events", format!("{} / {}", s.sessions, s.turns)),
            ]);
            if source == Source::OpenCode {
                "Cost comes from the local OpenCode database when the assistant message recorded one."
            } else {
                "Muse session logs record tokens but not cost, so no cost estimate is shown."
            }
        }
    };
    let cost = if source == Source::OpenCode {
        "Recorded cost"
    } else if s.unpriced {
        "Est. API-equivalent cost • excludes unpriced models"
    } else {
        "Est. API-equivalent cost"
    };
    match source {
        Source::Muse => values.push(("Total tokens", tokens(t.total))),
        _ => values.push((cost, money(s.cost))),
    }
    let muted = cx.theme().muted_foreground;
    vec![
        cards(values, cx),
        div().text_xs().text_color(muted).child(tr(note)),
        chart(source, report, hidden, cx),
        breakdown(
            source,
            "By model",
            ("Top model:", s.top_model.clone().filter(|m| !m.is_empty())),
            &report.models,
            cx,
        ),
        breakdown(
            source,
            "By project",
            ("Top project:", s.top_project.clone()),
            &report.projects,
            cx,
        ),
        recent(source, &report.sessions, cx),
    ]
}

/// How long agents worked: days and hours, hours and minutes, or minutes.
fn duration(milliseconds: u64) -> String {
    let minutes = milliseconds / 60_000;
    let (hours, days) = (minutes / 60, minutes / 1440);
    if days > 0 {
        trf("{}d {}h", &[&days.to_string(), &(hours % 24).to_string()])
    } else if hours > 0 {
        trf(
            "{}h {}m",
            &[&hours.to_string(), &(minutes % 60).to_string()],
        )
    } else {
        trf("{}m", &[&minutes.to_string()])
    }
}

fn since(milliseconds: i64) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(milliseconds).ok()?;
    let at = jiff::tz::TimeZone::system().to_datetime(at);
    Some(trf("Tracking since {}", &[&crate::dates::day_year(at)]))
}

/// What the agents of orcxide did, above what they used.
fn totals(totals: &Totals, cx: &Context<Workbench>) -> Div {
    let shown = div()
        .flex()
        .flex_col()
        .gap_2()
        .debug_selector(|| "stats-totals".to_owned());
    if totals.total_agents_spawned == 0 && totals.total_prs_created == 0 {
        return shown.child(
            div()
                .p_8()
                .flex()
                .justify_center()
                .rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(cx.theme().border)
                .text_color(cx.theme().muted_foreground)
                .child(tr("Start your first agent to begin tracking")),
        );
    }
    let values = vec![
        ("Agents spawned", totals.total_agents_spawned.to_string()),
        ("Time agents worked", duration(totals.total_agent_time_ms)),
        ("PRs created", totals.total_prs_created.to_string()),
    ];
    shown
        .child(cards(values, cx))
        .children(totals.first_event_at.and_then(since).map(|since| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(since)
        }))
}

impl Workbench {
    fn tracking_header(&self, source: Source, cx: &Context<Self>) -> Div {
        let on = self.tracked(source);
        let (title, enable, id) = match source {
            Source::Claude => (
                "Claude Usage Tracking",
                "Enable Claude usage analytics",
                "track-claude",
            ),
            Source::Codex => (
                "Codex Usage Tracking",
                "Enable Codex usage analytics",
                "track-codex",
            ),
            Source::OpenCode => (
                "OpenCode Usage Tracking",
                "Enable OpenCode usage analytics",
                "track-opencode",
            ),
            Source::Muse => (
                "Muse Usage Tracking",
                "Enable Muse usage analytics",
                "track-muse",
            ),
        };
        let status = if !on {
            tr(match source {
                Source::Claude => {
                    "Reads local Claude usage logs to show token, model, and session stats."
                }
                Source::Codex => {
                    "Reads local Codex usage logs to show token, model, and session stats."
                }
                Source::OpenCode => {
                    "Reads local OpenCode usage logs to show token, model, and session stats."
                }
                Source::Muse => {
                    "Reads local Muse session logs to show token, model, and session stats."
                }
            })
            .to_owned()
        } else if let Some(at) = &self.stats.updated {
            trf("Updated {}", &[&crate::dates::full(at.datetime())])
        } else {
            tr("Not scanned yet").to_owned()
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr(title)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(status),
                    ),
            )
            .children(self.sharable(source).then(|| {
                div()
                    .id("stats-share")
                    .debug_selector(|| "stats-share".to_owned())
                    .cursor_pointer()
                    .tooltip(|window, cx| Tooltip::new(tr("Share usage")).build(window, cx))
                    .child(Icon::new(IconName::Share2).size_4())
                    .on_click(cx.listener(move |this, _, _, cx| this.open_share(source, cx)))
            }))
            .children(on.then(|| {
                div()
                    .id("stats-refresh")
                    .debug_selector(|| "stats-refresh".to_owned())
                    .cursor_pointer()
                    .child(Icon::new(IconName::RefreshCw).size_4())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_stats(cx)))
            }))
            .child(
                button(id, if on { "Turn off" } else { enable }, cx).on_click(cx.listener(
                    move |this, _, window, cx| this.track_usage(source, !on, window, cx),
                )),
            )
    }

    /// Claude and Codex, once there is something to show of them.
    fn sharable(&self, source: Source) -> bool {
        matches!(source, Source::Claude | Source::Codex)
            && self.tracked(source)
            && self
                .stats
                .reports
                .get(&source)
                .is_some_and(|r| r.summary.turns > 0)
    }

    fn stats_filters(&self, source: Option<Source>, cx: &Context<Self>) -> Div {
        let all = match source {
            Some(Source::Claude) => "All local Claude usage",
            Some(Source::Codex) => "All local Codex usage",
            Some(Source::OpenCode) => "All local OpenCode usage",
            Some(Source::Muse) => "All local Muse usage",
            None => "All local usage",
        };
        let scopes = [
            (Scope::Worktrees, tr("orcxide worktrees only")),
            (Scope::All, tr(all)),
        ];
        let ranges = [
            (Range::Week, tr("Last 7 days")),
            (Range::Month, tr("Last 30 days")),
            (Range::Quarter, tr("Last 90 days")),
            (Range::All, tr("All time")),
        ];
        // The two controls number their segments alike: each needs an id of its own around it.
        let scope = segments_of(&scopes, self.stats.scope, cx, |this, scope, window, cx| {
            this.set_stats_scope(scope, window, cx);
        });
        let range = segments_of(&ranges, self.stats.range, cx, |this, range, window, cx| {
            this.set_stats_range(range, window, cx);
        });
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .id("stats-scope")
                    .debug_selector(|| "stats-scope".to_owned())
                    .child(scope),
            )
            .child(div().id("stats-range").child(range))
    }

    fn provider_pane(&self, source: Source, cx: &Context<Self>) -> Vec<Div> {
        let mut shown = vec![self.tracking_header(source, cx)];
        if !self.tracked(source) {
            return shown;
        }
        shown.push(self.stats_filters(Some(source), cx));
        let empty = match source {
            Source::Claude => "No local Claude usage found yet for this scope.",
            Source::Codex => "No local Codex usage found yet for this scope.",
            Source::OpenCode => "No local OpenCode usage found yet for this scope.",
            Source::Muse => "No local Muse usage found yet for this scope.",
        };
        match self.stats.reports.get(&source) {
            Some(report) if report.summary.turns > 0 || !report.sessions.is_empty() => {
                shown.extend(figures(source, report, &self.stats.hidden, cx));
            }
            Some(_) => shown.push(div().child(tr(empty))),
            None => shown.push(div().child(tr("Scanning local usage logs…"))),
        }
        shown
    }

    fn overview_pane(&self, cx: &Context<Self>) -> Vec<Div> {
        let tracked: Vec<_> = SOURCES
            .into_iter()
            .filter(|&source| self.tracked(source))
            .collect();
        if tracked.is_empty() {
            let enable = SOURCES.map(|source| {
                let (id, label) = match source {
                    Source::Claude => ("overview-claude", "Enable Claude"),
                    Source::Codex => ("overview-codex", "Enable Codex"),
                    Source::OpenCode => ("overview-opencode", "Enable OpenCode"),
                    Source::Muse => ("overview-muse", "Enable Muse"),
                };
                button(id, label, cx).on_click(cx.listener(move |this, _, window, cx| {
                    this.track_usage(source, true, window, cx);
                }))
            });
            return vec![
                section(
                    tr("Start tracking tokens").to_owned(),
                    tr("Enable a provider to scan local agent logs and build the combined token ledger.")
                        .to_owned(),
                    cx,
                )
                .child(div().flex().gap_2().children(enable)),
            ];
        }
        let reports: Vec<_> = tracked
            .iter()
            .filter_map(|source| Some((*source, self.stats.reports.get(source)?)))
            .collect();
        let mut total = 0;
        let (mut fresh, mut cached) = (0, 0);
        let mut cost = None;
        let mut days = std::collections::BTreeSet::new();
        for (source, report) in &reports {
            let t = &report.summary.tokens;
            total += t.total;
            match source {
                Source::Claude => {
                    fresh += t.input;
                    cached += t.cache_read + t.cache_write;
                }
                Source::Codex | Source::OpenCode | Source::Muse => {
                    fresh += t.input.saturating_sub(t.cache_read);
                    cached += t.cache_read;
                }
            }
            if let Some(more) = report.summary.cost {
                *cost.get_or_insert(0.0) += more;
            }
            days.extend(report.days.iter().map(|(day, _)| *day));
        }
        let values = vec![
            ("Total tokens", tokens(total)),
            ("Est. cost", money(cost)),
            ("Active days", days.len().to_string()),
            ("Cache share", share(cached, fresh + cached)),
        ];
        let mut shown = vec![self.stats_filters(None, cx), cards(values, cx)];
        shown.extend(self.overview_details(&reports, cx));
        shown
    }

    /// The week's credits of Grok, as the status bar has them.
    fn grok_pane(&self, cx: &Context<Self>) -> Vec<Div> {
        let account = self.rates.account(Provider::Grok, None);
        let reading = account.and_then(|a| a.reading.as_ref());
        let title = div()
            .font_weight(FontWeight::SEMIBOLD)
            .child(tr("Grok usage"));
        let muted = cx.theme().muted_foreground;
        let said = |text: &'static str| div().text_xs().text_color(muted).child(tr(text));
        if reading.is_none_or(|r| r.status == Status::Unavailable && !r.has_data()) {
            let from = "Weekly subscription credits from Grok CLI OAuth (~/.grok/auth.json). Same source as the status bar.";
            return vec![title, said(from)];
        }
        let weekly = reading.and_then(|r| r.weekly);
        let used = weekly.map_or_else(
            || "—".to_owned(),
            |w| format!("{}%", w.used_percent.round()),
        );
        let reset = weekly.and_then(|w| w.resets).and_then(|at| {
            let at = jiff::Timestamp::from_second(i64::try_from(at).ok()?).ok()?;
            let at = jiff::tz::TimeZone::system().to_datetime(at);
            Some(crate::dates::day_time(at))
        });
        let values = vec![
            ("Weekly credits used", used),
            (
                "Billing period reset",
                reset.unwrap_or_else(|| "—".to_owned()),
            ),
        ];
        let refresh = button("stats-grok-refresh", "Refresh", cx).on_click(
            cx.listener(|this, _, window, cx| this.refresh_usage(Provider::Grok, true, window, cx)),
        );
        vec![title, cards(values, cx), div().flex().child(refresh)]
    }

    /// The page under "Stats & Usage".
    pub(in crate::workbench) fn stats_view(&self, cx: &Context<Self>) -> Div {
        let tabs = [
            (Tab::Overview, tr("Overview")),
            (Tab::Claude, "Claude"),
            (Tab::Codex, "Codex"),
            (Tab::OpenCode, "OpenCode"),
            (Tab::Muse, "Muse"),
            (Tab::Grok, "Grok"),
        ];
        let shown = match self.stats.tab {
            Tab::Overview => self.overview_pane(cx),
            Tab::Claude => self.provider_pane(Source::Claude, cx),
            Tab::Codex => self.provider_pane(Source::Codex, cx),
            Tab::OpenCode => self.provider_pane(Source::OpenCode, cx),
            Tab::Muse => self.provider_pane(Source::Muse, cx),
            Tab::Grok => self.grok_pane(cx),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(Self::totals(cx).map(|totals| self::totals(&totals, cx)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Usage Analytics")),
            )
            .child(
                div().flex().child(
                    segments_of(&tabs, self.stats.tab, cx, |this, tab, _, cx| {
                        this.set_stats_tab(tab, cx);
                    })
                    .debug_selector(|| "stats-tabs".to_owned()),
                ),
            )
            .children(shown)
            .when(self.stats.scanning, |page| {
                page.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Scanning local usage logs…")),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{duration, money, share, tokens};

    #[test]
    fn counts_and_costs_are_written_as_orca_writes_them() {
        assert_eq!(tokens(999), "999");
        assert_eq!(tokens(12_345), "12.3k");
        assert_eq!(tokens(999_960), "1.0M");
        assert_eq!(tokens(1_200_000_000), "1.2B");
        assert_eq!(money(Some(0.004)), "$0.0040");
        assert_eq!(money(Some(12.5)), "$12.50");
        assert_eq!(share(1, 4), "25%");
        assert_eq!(share(0, 0), "n/a");
        assert_eq!(duration(0), "0m");
        assert_eq!(duration(3 * 3_600_000 + 120_000), "3h 2m");
        assert_eq!(duration(49 * 3_600_000), "2d 1h");
    }
}
