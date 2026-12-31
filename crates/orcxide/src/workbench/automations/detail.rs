// The page of one automation, what it shows and its wording follow Orca (https://github.com/stablyai/orca), commit
// ff0a65441:
//   src/renderer/src/components/automations/details/AutomationDetail.tsx
//   src/renderer/src/components/automations/details/AutomationDetailHealth.tsx
//   src/renderer/src/components/automations/details/AutomationPromptDisclosure.tsx
//   src/renderer/src/components/automations/details/AutomationRecentRunsRail.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One automation: how it stands, what it is told to do, how it is set and its newest runs.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;

use super::listing;
use super::runs::{Shown, status};
use super::words;
use crate::automations::{Automation, Outcome, Run};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::bot_cards::agent_name;
use crate::workbench::dialog::button;
use crate::workbench::page::nothing;

/// The newest runs that stand beside the settings, and the lines of a prompt before "Show more".
pub(super) const RECENT: usize = 8;
const PROMPT_LINES: usize = 8;

/// What the runs cost together, in dollars, with the tokens and how many of them told; a run whose model has no
/// price leaves a `+` behind the sum.
fn spend(runs: &[&Run]) -> Option<(String, u64, usize)> {
    let used: Vec<_> = runs.iter().filter_map(|run| run.usage.as_ref()).collect();
    if used.is_empty() {
        return None;
    }
    let tokens = used.iter().map(|usage| usage.tokens).sum();
    let priced: Vec<f64> = used
        .iter()
        .filter_map(|usage| {
            usage
                .cost
                .as_deref()?
                .trim_start_matches(['$', '<'])
                .parse()
                .ok()
        })
        .collect();
    let cost = if priced.is_empty() {
        "\u{2014}".to_owned()
    } else {
        let sum: f64 = priced.iter().sum();
        let places = if sum > 0. && sum < 0.01 { 4 } else { 2 };
        let more = if priced.len() < used.len() { "+" } else { "" };
        format!("${sum:.places$}{more}")
    };
    Some((cost, tokens, used.len()))
}

/// The time that a run may start late, as it is said.
fn grace(minutes: u32) -> String {
    match minutes {
        0 => tr("No grace").to_owned(),
        1 => trf("{} minute", &["1"]),
        m if m < 60 => trf("{} minutes", &[&m.to_string()]),
        60 => trf("{} hour", &["1"]),
        m => trf("{} hours", &[&(f64::from(m) / 60.).to_string()]),
    }
}

/// A section of the page with its title over a line.
fn section(title: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .text_color(theme.muted_foreground)
                .child(tr(title)),
        )
}

fn properties(rows: Vec<(&'static str, String)>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .children(rows.into_iter().map(|(label, value)| {
            div()
                .flex()
                .gap_3()
                .child(div().w_32().flex_none().text_color(muted).child(tr(label)))
                .child(div().flex_1().min_w_0().child(value))
        }))
}

/// One of the three cells that say how the automation is doing.
fn health(label: &'static str, value: String, detail: Option<String>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex_1()
        .min_w_0()
        .px_3()
        .py_2()
        .child(div().text_xs().text_color(muted).child(tr(label)))
        .child(
            div()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
        .children(detail.map(|detail| div().truncate().text_xs().text_color(muted).child(detail)))
}

impl Workbench {
    /// The page of the automation `shown` is of.
    pub(super) fn detail_page(
        &self,
        automation: &Automation,
        shown: &Shown,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let now = Timestamp::now().as_second();
        let runs: Vec<&Run> = shown.runs().collect();
        let latest = runs.first().copied();
        let failure = latest.and_then(|run| match &run.outcome {
            Outcome::Failed(why) => Some(why.clone()),
            _ => None,
        });
        let failure = failure.map(|why| {
            div()
                .debug_selector(|| "automation-failed".to_owned())
                .rounded_md()
                .border_1()
                .border_color(cx.theme().danger)
                .px_3()
                .py_2()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Last run failed.")),
                )
                .child(div().text_color(muted).child(why))
        });
        let (next, next_full) = words::next_run(automation, now);
        let last = latest.map_or_else(
            || (tr("Not run yet").to_owned(), None),
            |run| {
                let when = format!(
                    "{} · {}",
                    words::relative(run.at, now),
                    words::date_time(run.listed_at())
                );
                (tr(status(run)).to_owned(), Some(when))
            },
        );
        let spent = spend(&runs);
        let (cost, detail) = spent.map_or_else(
            || (tr("No runs").to_owned(), None),
            |(cost, tokens, known)| {
                let count = runs.len();
                let said = if count == 1 {
                    "{} tokens · {}/{} run reported"
                } else {
                    "{} tokens · {}/{} runs reported"
                };
                let numbers = [tokens.to_string(), known.to_string(), count.to_string()];
                let detail = trf(said, &[&numbers[0], &numbers[1], &numbers[2]]);
                (cost, Some(detail))
            },
        );
        let strip = div()
            .flex()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(health("Last run", last.0, last.1, cx))
            .child(health("Next run", next.clone(), next_full, cx))
            .child(health("Est. spend", cost, detail, cx));
        let columns = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(360.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.prompt_section(automation, cx))
                    .child(Self::settings_of(automation, cx)),
            )
            .child(self.recent_rail(&runs, shown, cx));
        div()
            .debug_selector(|| "automation-detail".to_owned())
            .flex()
            .flex_col()
            .gap_3()
            .child(self.detail_header(automation, &next, cx))
            .children(failure)
            .child(strip)
            .child(columns)
    }

    fn detail_header(&self, automation: &Automation, next: &str, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let back = button("runs-back", tr("Back"), false, cx)
            .debug_selector(|| "runs-back".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                this.automations.shown = None;
                cx.notify();
            }));
        let badge = if automation.paused {
            "Paused"
        } else {
            "Active"
        };
        let (name, paused) = (automation.name.clone(), automation.paused);
        let toggle = button(
            "automation-toggle",
            tr(if paused { "Resume" } else { "Pause" }),
            false,
            cx,
        )
        .debug_selector(|| "automation-toggle".to_owned())
        .on_click(cx.listener(move |this, _, _, cx| this.pause_listed(&name, !paused, cx)));
        let was = automation.clone();
        let edit = button("automation-edit", tr("Edit"), false, cx).on_click(cx.listener(
            move |this, _, window, cx| this.edit_automation(Some(was.clone()), window, cx),
        ));
        let name = automation.name.clone();
        let run = button("automation-run-now", tr("Run Now"), true, cx).on_click(
            cx.listener(move |_, _, window, cx| Self::automation("run", name.clone(), window, cx)),
        );
        let name = automation.name.clone();
        let delete = button("automation-delete", tr("Delete automation"), false, cx)
            .debug_selector(|| "automation-delete".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_listed_deletion(name.clone(), window, cx);
            }));
        let meta = format!(
            "{} · {} · {next}",
            words::cadence(automation),
            self.automation_project(automation)
        );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(back)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(automation.name.clone()),
                    )
                    .child(
                        div()
                            .px_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border)
                            .text_xs()
                            .child(tr(badge)),
                    )
                    .child(div().flex_1())
                    .child(toggle)
                    .child(edit)
                    .child(run)
                    .child(delete),
            )
            .child(div().text_color(muted).child(meta))
    }

    fn prompt_section(&self, automation: &Automation, cx: &Context<Self>) -> Div {
        let open = self.automations.prompt_open;
        let long =
            automation.prompt.lines().count() > PROMPT_LINES || automation.prompt.len() > 640;
        let more = long.then(|| {
            let label = if open { "Show less" } else { "Show more" };
            div().px_2().py_1().child(
                button("automation-prompt-more", tr(label), false, cx)
                    .debug_selector(|| "automation-prompt-more".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.automations.prompt_open = !this.automations.prompt_open;
                        cx.notify();
                    })),
            )
        });
        let copy = Clipboard::new("automation-prompt-copy").value(automation.prompt.clone());
        section("Prompt", cx)
            .child(div().flex().justify_end().px_2().child(copy))
            .child(
                div()
                    .px_3()
                    .pb_2()
                    .when(!open, |body| body.line_clamp(PROMPT_LINES))
                    .child(automation.prompt.clone()),
            )
            .children(more)
    }

    fn settings_of(automation: &Automation, cx: &Context<Self>) -> Div {
        let precheck = automation
            .precheck
            .as_ref()
            .map_or_else(|| tr("None").to_owned(), Clone::clone);
        let schedule = vec![
            ("Repeats", words::cadence(automation)),
            ("Missed-run grace", grace(automation.grace_minutes)),
            ("Precheck", precheck),
        ];
        let session = if automation.reuse {
            tr("Reuse live session")
        } else {
            tr("Fresh each run")
        };
        let execution = vec![
            ("Agent", agent_name(listing::kind(automation)).to_owned()),
            ("Run location", automation.directory.display().to_string()),
            ("Session", session.to_owned()),
        ];
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_3()
            .child(
                section("Schedule", cx)
                    .flex_1()
                    .min_w(px(320.))
                    .child(properties(schedule, cx)),
            )
            .child(
                section("Execution", cx)
                    .flex_1()
                    .min_w(px(320.))
                    .child(properties(execution, cx)),
            )
    }

    fn recent_rail(&self, runs: &[&Run], shown: &Shown, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rail = section("Recent runs", cx).w(px(300.)).flex_none();
        if runs.is_empty() {
            return rail.child(div().px_3().py_2().child(nothing(tr("No runs yet."), cx)));
        }
        let Some(name) = shown.of.clone() else {
            return rail;
        };
        let rows = runs.iter().take(RECENT).enumerate().map(|(index, &run)| {
            let said = status(run);
            let dot = match said {
                "Failed" => cx.theme().danger,
                "Done" => cx.theme().success,
                _ => muted,
            };
            let cursor = self.automations.run_cursor.as_ref();
            let current = cursor.is_some_and(|(n, id)| *n == name && *id == run.id);
            let (of, wanted) = (name.clone(), run.clone());
            div()
                .id(("automation-recent", index))
                .debug_selector(move || format!("automation-recent-{index}"))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .cursor_pointer()
                .relative()
                .when(current, |row| row.bg(cx.theme().sidebar_accent))
                .children(current.then(|| self.follow_cursor()))
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(div().size(px(6.)).flex_none().rounded_full().bg(dot))
                .child(div().flex_1().min_w_0().truncate().child(tr(said)))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(words::date_time(run.at)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.show_runs(Some(of.clone()), Some((&of, &wanted)), cx);
                }))
        });
        let count = runs.len().to_string();
        let all = if runs.len() == 1 {
            trf("All {} run", &[&count])
        } else {
            trf("All {} runs", &[&count])
        };
        let of = shown.of.clone();
        rail.children(rows).child(
            div().px_2().py_1().child(
                button("automation-all-runs", all, false, cx)
                    .debug_selector(|| "automation-all-runs".to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_runs(of.clone(), None, cx);
                        if let Some(shown) = &mut this.automations.shown {
                            shown.listed = true;
                        }
                    })),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{grace, spend};
    use crate::automations::{Cause, Outcome, Run, RunUsage};

    #[test]
    fn what_the_runs_cost_is_summed_and_marked_where_a_price_is_missing() {
        let run = |cost: Option<&str>| {
            let mut run = Run::new(0, Outcome::Missed, Cause::Scheduled);
            run.usage = Some(RunUsage {
                tokens: 10,
                cost: cost.map(str::to_owned),
            });
            run
        };
        let (priced, other) = (run(Some("$0.40")), run(None));
        let both = spend(&[&priced, &priced]).expect("usage");
        assert_eq!(both, ("$0.80".to_owned(), 20, 2));
        let some = spend(&[&priced, &other]).expect("usage");
        assert_eq!(some.0, "$0.40+");
        let none = Run::new(0, Outcome::Missed, Cause::Scheduled);
        assert_eq!(spend(&[&none]), None);
        assert_eq!(grace(0), "No grace");
    }
}
