// The header and the rows of the list of automations follow Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7:
//   src/renderer/src/components/automations/listing/AutomationListTableHeader.tsx
//   src/renderer/src/components/automations/listing/AutomationListLocalRow.tsx
//   src/renderer/src/components/automations/listing/AutomationListNextRunCell.tsx
//   src/renderer/src/components/automations/listing/AutomationListLastRunCell.tsx
//   src/renderer/src/components/automations/listing/automation-list-last-run.ts
//   src/renderer/src/components/automations/listing/automations-table-layout.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The table of the automations: what it is called, where it runs, when it runs next and how it went last.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::Workbench;
use super::super::bot_cards::agent_name;
use super::super::dialog::button;
use super::{listing, row_menu, runs, words};
use crate::automations::{Automation, Run};
use crate::i18n::{tr, trf};

/// A cell of a fixed width.
fn cell(width: f32) -> Div {
    div().w(px(width)).flex_none().min_w_0().truncate()
}

const PROJECT: f32 = 144.;
const NEXT: f32 = 160.;
const LAST: f32 = 160.;
const ACTIONS: f32 = 32.;

/// The last run, as "Done 2h ago", and whether it failed.
fn last_run(last: Option<&Run>, now: i64) -> (String, String, bool) {
    let Some(run) = last else {
        let never = words::never().to_owned();
        return (never.clone(), never, false);
    };
    let status = tr(runs::status(run));
    (
        trf("{} {}", &[status, &words::relative(run.at, now)]),
        format!("{status} · {}", words::date_time(run.at)),
        runs::status(run) == "Failed",
    )
}

impl Workbench {
    /// The headings of the columns; those of the name and of the last run order the list.
    pub(super) fn automations_header(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let sorted = |id: &'static str, label: &'static str, column: listing::Column| {
            let sort = self.automations.sort.filter(|sort| sort.column == column);
            let arrow = sort.map_or("", |sort| {
                if sort.descending {
                    " \u{2193}"
                } else {
                    " \u{2191}"
                }
            });
            button(id, format!("{}{arrow}", tr(label)), sort.is_some(), cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let sort = listing::sorted(this.automations.sort, column);
                    this.automations.sort = Some(sort);
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_2()
            .text_xs()
            .text_color(muted)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().flex_1().min_w(px(224.)).flex().child(sorted(
                "sort-name",
                "Name",
                listing::Column::Name,
            )))
            .child(cell(PROJECT).child(tr("Project")))
            .child(cell(NEXT).child(tr("Next run")))
            .child(cell(LAST).flex().child(sorted(
                "sort-last-run",
                "Last run",
                listing::Column::LastRun,
            )))
            .child(cell(ACTIONS))
    }

    /// The name of the project that the automation runs in, or of the bot whose it is.
    pub(super) fn automation_project(&self, automation: &Automation) -> String {
        if let Some(bot) = self.bot_of(Some(&automation.directory)) {
            return bot.name;
        }
        let project = self.sidebar.projects.iter().find(|project| {
            project.repository.path == automation.directory
                || project
                    .worktrees
                    .iter()
                    .any(|worktree| worktree.path == automation.directory)
        });
        project.map_or_else(
            || tr("Unknown project").to_owned(),
            |project| project.repository.name.clone(),
        )
    }

    pub(super) fn listed_row(
        &self,
        index: usize,
        automation: &Automation,
        last: Option<&Run>,
        now: i64,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let (next, next_full) = words::next_run(automation, now);
        let (last_said, last_full, failed) = last_run(last, now);
        let dot = last.is_some().then(|| {
            let color = if failed { cx.theme().danger } else { muted };
            div().size(px(6.)).flex_none().rounded_full().bg(color)
        });
        let history = automation.name.clone();
        let current = self.automations.cursor.as_deref() == Some(automation.name.as_str());
        let (workbench, menued) = (cx.weak_entity(), automation.clone());
        let (more, of_more) = (cx.weak_entity(), automation.clone());
        let agent = agent_name(listing::kind(automation)).to_owned();
        let project = self.automation_project(automation);
        let told = |id: &'static str, text: String| {
            div().id((id, index)).truncate().tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
            })
        };
        div()
            .id(("automation-row", index))
            .debug_selector(move || format!("automation-row-{index}"))
            .relative()
            .when(current, |row| row.bg(cx.theme().sidebar_accent))
            .children(current.then(|| self.follow_cursor()))
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .whitespace_nowrap()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show_runs(Some(history.clone()), None, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(224.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(automation.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .debug_selector(move || format!("automation-when-{index}"))
                            .child(format!("{} · {agent}", words::cadence(automation))),
                    ),
            )
            .child(cell(PROJECT).text_color(muted).child(project))
            .child(cell(NEXT).text_color(muted).child(
                told("automation-next", next_full.unwrap_or_else(|| next.clone())).child(next),
            ))
            .child(
                cell(LAST)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(if failed { cx.theme().danger } else { muted })
                    .children(dot)
                    .child(told("automation-last", last_full).child(last_said)),
            )
            .child(
                cell(ACTIONS).child(
                    Button::new(("automation-more", index))
                        .debug_selector(move || format!("automation-more-{index}"))
                        .icon(IconName::Ellipsis)
                        .ghost()
                        .xsmall()
                        .tooltip(tr("Automation actions"))
                        // The row below is not to be opened by the press.
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .dropdown_menu(move |menu, _, _| row_menu(menu, &more, &of_more)),
                ),
            )
            .context_menu(move |menu, _, _| row_menu(menu, &workbench, &menued))
    }
}
