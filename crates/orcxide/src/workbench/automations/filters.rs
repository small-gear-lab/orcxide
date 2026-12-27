// The "Filters" menu of the automations and the chips of what narrows the list follow Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/automations/listing/AutomationListFilterMenu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the list of the automations is narrowed by, chosen in a menu and shown as chips.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::AGENTS;

use super::super::Workbench;
use super::super::bot_cards::agent_name;
use super::super::dialog::button;
use super::listing::{Filter, LastRun, Status};
use crate::i18n::tr;

/// Which of the three is open in the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Status,
    LastRun,
    Agent,
}

/// A change to what narrows the list.
type Change = Box<dyn Fn(&mut Filter)>;

/// A choice of the menu.
struct Choice {
    id: String,
    label: String,
    on: bool,
    change: Change,
}

impl Choice {
    fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        on: bool,
        change: impl Fn(&mut Filter) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on,
            change: Box::new(change),
        }
    }
}

/// What can be chosen in a section.
fn choices(section: Section, filter: &Filter, sought: &str) -> Vec<Choice> {
    match section {
        Section::Status => Status::ALL
            .into_iter()
            .map(|(status, id, label)| {
                Choice::new(id, tr(label), filter.status == status, move |filter| {
                    filter.status = status;
                })
            })
            .collect(),
        Section::LastRun => LastRun::ALL
            .into_iter()
            .map(|(last_run, id, label)| {
                Choice::new(id, tr(label), filter.last_run == last_run, move |filter| {
                    filter.last_run = last_run;
                })
            })
            .collect(),
        Section::Agent => {
            let all = Choice::new("agent-all", tr("All"), filter.agents.is_empty(), |filter| {
                filter.agents.clear();
            });
            let sought = sought.trim().to_lowercase();
            let agents = AGENTS.iter().filter(|agent| {
                agent.name.to_lowercase().contains(&sought) || agent.id.contains(&sought)
            });
            let agents = agents.map(|agent| {
                let on = filter.agents.iter().any(|one| one == agent.id);
                Choice::new(format!("agent-{}", agent.id), agent.name, on, |filter| {
                    let id = agent.id.to_owned();
                    if filter.agents.contains(&id) {
                        filter.agents.retain(|one| *one != id);
                    } else {
                        filter.agents.push(id);
                    }
                })
            });
            std::iter::once(all).chain(agents).collect()
        }
    }
}

/// A line of the menu.
fn line(id: String, mark: &'static str, label: String, cx: &App) -> Stateful<Div> {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|row| row.bg(cx.theme().accent))
        .child(div().w_3().flex_none().child(mark))
        .child(label)
}

impl Workbench {
    fn narrow_automations(&mut self, change: &dyn Fn(&mut Filter), cx: &mut Context<Self>) {
        change(&mut self.automations.filter);
        cx.notify();
    }

    /// The "Filters" button, with how many narrow the list, and its menu.
    pub(super) fn automation_filter_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let count = self.automations.filter.count();
        let said = if count > 0 {
            format!("{} {count}", tr("Filters"))
        } else {
            tr("Filters").to_owned()
        };
        let trigger = Button::new("automation-filters")
            .debug_selector(|| "automation-filters".to_owned())
            .icon(IconName::ListFilter)
            .label(said)
            .outline()
            .small();
        let workbench = cx.weak_entity();
        Popover::new("automation-filter-menu")
            .trigger(trigger)
            .content(move |_, _, cx| {
                let menu = workbench
                    .upgrade()
                    .map(|this| this.update(cx, |this, cx| this.automation_filter_rows(cx)));
                div().children(menu)
            })
    }

    fn automation_filter_rows(&self, cx: &Context<Self>) -> Div {
        let filter = &self.automations.filter;
        let search = self.automations.agent_search.as_ref();
        let sought = search.map_or_default(|(input, _)| input.read(cx).value().to_string());
        let sections = [
            (Section::Status, "filter-status", "Status"),
            (Section::LastRun, "filter-last-run", "Last run"),
            (Section::Agent, "filter-agent", "Agent"),
        ];
        let mut menu = div().flex().flex_col().w(px(224.)).text_sm();
        for (section, id, label) in sections {
            let open = self.automations.filtering == Some(section);
            let mark = if open { "\u{25be}" } else { "\u{25b8}" };
            let heading = line(id.to_owned(), mark, tr(label).to_owned(), cx).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.automations.filtering = (!open).then_some(section);
                    cx.notify();
                }),
            );
            menu = menu.child(heading);
            if !open {
                continue;
            }
            let field = search.filter(|_| section == Section::Agent);
            let field = field.map(|(input, _)| div().p_1().child(Input::new(input).small()));
            let found = choices(section, filter, &sought);
            // "All" alone is left when the search finds no agent.
            let none = (section == Section::Agent && found.len() == 1).then(|| {
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("No agents match your search."))
            });
            let rows = found.into_iter().map(|choice| {
                let mark = if choice.on { "\u{2713}" } else { "" };
                let change = choice.change;
                line(choice.id, mark, choice.label, cx).on_click(
                    cx.listener(move |this, _, _, cx| this.narrow_automations(&*change, cx)),
                )
            });
            menu = menu.children(field).child(
                div()
                    .id("automation-filter-choices")
                    .pl_3()
                    .max_h(px(256.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows)
                    .children(none),
            );
        }
        let clear = filter.narrows().then(|| {
            line(
                "clear-filters".to_owned(),
                "",
                tr("Clear filters").to_owned(),
                cx,
            )
            .border_t_1()
            .border_color(cx.theme().border)
            .on_click(cx.listener(|this, _, _, cx| {
                this.narrow_automations(&|filter| *filter = Filter::default(), cx);
            }))
        });
        menu.children(clear)
    }

    /// What narrows the list, each to be taken away.
    pub(super) fn automation_filter_chips(&self, cx: &Context<Self>) -> Option<Div> {
        let filter = &self.automations.filter;
        let chip = |id: &'static str,
                    label: &'static str,
                    value: String,
                    change: fn(&mut Filter)| {
            let said = format!("{}: {value}", tr(label));
            button(id, format!("{said} \u{00d7}"), false, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| this.narrow_automations(&change, cx)))
        };
        let status = Status::ALL.into_iter().skip(1);
        let status = status
            .filter(|(status, ..)| filter.status == *status)
            .map(|(.., label)| {
                chip("chip-status", "Status", tr(label).to_owned(), |f| {
                    f.status = Status::All;
                })
            });
        let last = LastRun::ALL.into_iter().skip(1);
        let last = last
            .filter(|(last, ..)| filter.last_run == *last)
            .map(|(.., label)| {
                chip("chip-last-run", "Last run", tr(label).to_owned(), |f| {
                    f.last_run = LastRun::All;
                })
            });
        let agents = (!filter.agents.is_empty()).then(|| {
            let names: Vec<_> = filter.agents.iter().map(|id| agent_name(id)).collect();
            chip("chip-agent", "Agent", names.join(", "), |f| {
                f.agents.clear();
            })
        });
        filter.narrows().then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(status)
                .children(last)
                .children(agents)
        })
    }
}
