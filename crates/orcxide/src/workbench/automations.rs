// The page of the automations, its rows and the menu of a row follow Orca (https://github.com/stablyai/orca),
// commit 544803b9c3fb:
//   src/renderer/src/components/automations/listing/AutomationsListPanel.tsx
//   src/renderer/src/components/automations/listing/AutomationListLocalRow.tsx
//   src/renderer/src/components/automations/listing/AutomationListSearchField.tsx
//   src/renderer/src/components/automations/authoring/AutomationDeleteDialogs.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The automations, as `orcxide automation` keeps them: what is due when, and how the last run ended.

mod editor;
mod listing;
mod runs;
#[cfg(test)]
mod tests;

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use jiff::Timestamp;

use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::page::nothing;
use super::sidebar_menu::entry;
use super::tours::TourTarget;
use super::{Overlay, Workbench};
use crate::automations::{Automation, Outcome, Run, Store};
use crate::cli::automation::run as command;
use crate::i18n::{tr, trf};

#[derive(Default)]
pub(super) struct Automations {
    /// Each with its newest run.
    list: Vec<(Automation, Option<Run>)>,
    said: Option<SharedString>,
    /// The runs of one of them, shown in place of the list.
    shown: Option<runs::Shown>,
    filter: listing::Filter,
    sort: Option<listing::Sort>,
    search: Option<(Entity<InputState>, Subscription)>,
    /// That of the list of all runs.
    run_search: Option<(Entity<InputState>, Subscription)>,
    run_status: runs::Which,
    /// The editor of one, shown in place of the list.
    form: Option<editor::Form>,
}

const fn ended(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Started(_) => "started",
        Outcome::Skipped => "skipped",
        Outcome::Failed(_) => "failed",
        Outcome::Missed => "missed",
        Outcome::Asked => "asked",
    }
}

fn read(store: Option<&Store>) -> Result<Vec<(Automation, Option<Run>)>, String> {
    // In tests there is none unless they say where.
    let Some(store) = store else {
        return Ok(Vec::new());
    };
    let mut history = store.history()?;
    // A wait runs once and is listed with its bot, never among the automations.
    Ok(store
        .automations()?
        .into_iter()
        .filter(|automation| automation.once.is_none())
        .map(|automation| {
            let runs = history.runs.remove(&automation.name);
            let last = runs.and_then(|mut runs| runs.pop());
            (automation, last)
        })
        .collect())
}

/// The menu of a row.
fn row_menu(
    menu: PopupMenu,
    workbench: &WeakEntity<Workbench>,
    automation: &Automation,
) -> PopupMenu {
    let (run, name, gone) = (
        automation.name.clone(),
        automation.name.clone(),
        automation.name.clone(),
    );
    let paused = automation.paused;
    let word = if paused { "Resume" } else { "Pause" };
    let was = automation.clone();
    menu.item(entry(workbench, "Run Now", move |_, window, cx| {
        Workbench::automation("run", run.clone(), window, cx);
    }))
    .item(entry(workbench, "Edit", move |this, window, cx| {
        this.edit_automation(Some(was.clone()), window, cx);
    }))
    .item(entry(workbench, word, move |this, _, cx| {
        this.pause_listed(&name, !paused, cx);
    }))
    .separator()
    .item(entry(workbench, "Delete", move |this, window, cx| {
        this.ask_listed_deletion(gone.clone(), window, cx);
    }))
}

impl Workbench {
    pub(super) fn toggle_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Automations);
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay == Some(Overlay::Automations) {
            self.read_automations();
            self.automations.shown = None;
            let field = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
                let placeholder = placeholder.to_owned();
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                let changes = cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                });
                (input, changes)
            };
            if self.automations.search.is_none() {
                self.automations.search = Some(field(tr("Search automations"), window, cx));
                self.automations.run_search = Some(field(tr("Search runs…"), window, cx));
            }
        }
    }

    fn read_automations(&mut self) {
        let shown = self.automations.shown.take();
        let shown =
            shown.and_then(|shown| runs::read(self.bots.automations.as_ref(), shown.of, None).ok());
        let (list, said) = match read(self.bots.automations.as_ref()) {
            Ok(list) => {
                let said = list
                    .is_empty()
                    .then(|| tr("None yet: make one with `orcxide automation add`").into());
                (list, said)
            }
            Err(error) => (Vec::new(), Some(error.into())),
        };
        self.automations.list = list;
        self.automations.said = said;
        self.automations.shown = shown;
    }

    /// Stop an automation from starting by itself, or let it again.
    fn pause_listed(&mut self, name: &str, paused: bool, cx: &mut Context<Self>) {
        let now = Timestamp::now().as_second();
        let kept = self.bots.automations.as_ref();
        let kept = kept.map(|store| store.pause(name, paused, now));
        self.read_automations();
        self.read_bot_page(cx);
        if let Some(Err(error)) = kept {
            self.automations.said = Some(error.into());
        }
        cx.notify();
    }

    /// Ask before an automation and its runs are deleted.
    fn ask_listed_deletion(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.prefs.confirmations.automations {
            self.delete_listed(&name, cx);
            return;
        }
        let of_a_bot = self
            .automations
            .list
            .iter()
            .any(|(a, _)| a.name == name && a.agent.contains(':'));
        // What a run made stays, which is said where runs can make something.
        let lost = if of_a_bot {
            "Deletes its run history."
        } else {
            "Deletes its run history. Workspaces stay."
        };
        let title = trf("Delete “{}”?", &[&name]);
        let lines = vec![Line::Warning(tr(lost).to_owned())];
        let gone = Choice::new("delete-automation", "Delete", true, move |this, _, cx| {
            this.delete_listed(&name, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![gone], ticket, cx)
            .skippable("confirmations.automations");
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_listed(&mut self, name: &str, cx: &mut Context<Self>) {
        let removed = self.bots.automations.as_ref().map(|store| {
            store.change(|all| {
                all.retain(|a| a.name != name);
                Ok(())
            })
        });
        self.automations.shown = None;
        self.read_automations();
        self.read_bot_page(cx);
        if let Some(Err(error)) = removed {
            self.automations.said = Some(error.into());
        }
        cx.notify();
    }

    /// Run `orcxide automation WHAT NAME` aside, and read the list again.
    pub(super) fn automation(
        what: &'static str,
        name: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let doing = cx.background_spawn(async move {
            let words = [what.to_owned(), name];
            command(Path::new("/"), &words, false, &mut Vec::new())
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = doing.await;
            let _ = this.update(cx, |this, cx| {
                this.read_automations();
                this.read_bot_page(cx);
                if let Err(error) = done {
                    this.automations.said = Some(error.into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The search field, the choices of the filters and the headings that order the list.
    fn automations_toolbar(&self, cx: &Context<Self>) -> Div {
        let filter = &self.automations.filter;
        let chip = |id: &'static str, label: &'static str, on: bool| {
            button(id, tr(label), on, cx).debug_selector(move || id.to_owned())
        };
        let statuses = listing::Status::ALL.map(|(status, id, label)| {
            chip(id, label, filter.status == status).on_click(cx.listener(move |this, _, _, cx| {
                this.automations.filter.status = status;
                cx.notify();
            }))
        });
        let lasts = listing::LastRun::ALL.map(|(last_run, id, label)| {
            chip(id, label, filter.last_run == last_run).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.automations.filter.last_run = last_run;
                    cx.notify();
                },
            ))
        });
        let mut agents: Vec<&str> = self
            .automations
            .list
            .iter()
            .map(|(a, _)| a.agent.as_str())
            .collect();
        agents.sort_unstable();
        agents.dedup();
        // One agent alone is nothing to choose between.
        let choose = agents.len() > 1 || !filter.agents.is_empty();
        let agents = agents.into_iter().filter(|_| choose).enumerate();
        let agents = agents.map(|(at, agent)| {
            let on = filter.agents.iter().any(|one| one == agent);
            let chosen = agent.to_owned();
            button(("agent-filter", at), agent.to_owned(), on, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    let agents = &mut this.automations.filter.agents;
                    if agents.contains(&chosen) {
                        agents.retain(|one| *one != chosen);
                    } else {
                        agents.push(chosen.clone());
                    }
                    cx.notify();
                },
            ))
        });
        let label = |text: &'static str| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr(text))
        };
        let clear = filter.narrows().then(|| {
            chip("clear-filters", "Clear filters", false).on_click(cx.listener(|this, _, _, cx| {
                this.automations.filter = listing::Filter::default();
                cx.notify();
            }))
        });
        let too_long = self.automation_query(cx).len() > listing::QUERY;
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(self.automation_search())
            .children(too_long.then(|| label("Search text is too long — list is unfiltered")))
            .child(label("Status"))
            .children(statuses)
            .child(label("Last run"))
            .children(lasts)
            .children(agents)
            .children(clear)
            .children(self.sort_headings(cx))
    }

    fn sort_headings(&self, cx: &Context<Self>) -> [Stateful<Div>; 2] {
        [
            ("sort-name", "Name", listing::Column::Name),
            ("sort-last-run", "Last run", listing::Column::LastRun),
        ]
        .map(|(id, label, column)| {
            let sort = self.automations.sort.filter(|sort| sort.column == column);
            let arrow = sort.map_or("", |sort| {
                if sort.descending {
                    " \u{2193}"
                } else {
                    " \u{2191}"
                }
            });
            let text = format!("{}{arrow}", tr(label));
            button(id, text, sort.is_some(), cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let sort = listing::sorted(this.automations.sort, column);
                    this.automations.sort = Some(sort);
                    cx.notify();
                }))
        })
    }

    /// The buttons above the list.
    fn automations_actions(&self, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .gap_2()
            .child(
                div()
                    .relative()
                    .child(
                        button("add-automation", tr("New Automation"), false, cx)
                            .debug_selector(|| "add-automation".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit_automation(None, window, cx);
                            })),
                    )
                    .child(self.tour_anchor(TourTarget::AutomationAdd)),
            )
            .child(
                button("refresh-automations", tr("Refresh automations"), false, cx).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.read_automations();
                        cx.notify();
                    }),
                ),
            )
            .child(
                button("all-runs", tr("All runs"), false, cx)
                    .debug_selector(|| "all-runs".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.show_runs(None, None, cx))),
            )
    }

    fn listed_row(
        &self,
        index: usize,
        automation: &Automation,
        last: Option<&Run>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let when = automation
            .on
            .map_or_else(|| automation.schedule.clone(), |on| format!("on {on:?}"));
        let history = automation.name.clone();
        let (workbench, menued) = (cx.weak_entity(), automation.clone());
        let (more, of_more) = (cx.weak_entity(), automation.clone());
        div()
            .id(("automation-row", index))
            .debug_selector(move || format!("automation-row-{index}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .whitespace_nowrap()
            .child(automation.name.clone())
            .child(div().text_color(muted).child(when))
            .child(div().text_color(muted).child(automation.agent.clone()))
            .children(
                automation
                    .paused
                    .then(|| div().text_color(muted).child(tr("Paused"))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(automation.prompt.clone()),
            )
            .children(last.map(|run| div().text_color(muted).child(tr(ended(&run.outcome)))))
            .child(
                div()
                    .id(("automation-runs", index))
                    .px_2()
                    .cursor_pointer()
                    .relative()
                    .children((index == 0).then(|| self.tour_anchor(TourTarget::AutomationRuns)))
                    .debug_selector(move || format!("automation-runs-{index}"))
                    .child(tr("Runs"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_runs(Some(history.clone()), None, cx);
                    })),
            )
            .child(
                Button::new(("automation-more", index))
                    .debug_selector(move || format!("automation-more-{index}"))
                    .icon(IconName::Ellipsis)
                    .ghost()
                    .xsmall()
                    .tooltip(tr("Automation actions"))
                    .dropdown_menu(move |menu, _, _| row_menu(menu, &more, &of_more)),
            )
            .context_menu(move |menu, _, _| row_menu(menu, &workbench, &menued))
    }

    /// What is typed into the search field.
    fn automation_query(&self, cx: &App) -> String {
        self.automations
            .search
            .as_ref()
            .map_or_default(|(input, _)| input.read(cx).value().trim().to_owned())
    }

    fn automation_search(&self) -> Option<Div> {
        let (input, _) = self.automations.search.as_ref()?;
        Some(
            div()
                .w_64()
                .child(Input::new(input).small().cleanable(true)),
        )
    }

    pub(super) fn automations_view(&self, cx: &Context<Self>) -> AnyElement {
        let query = self.automation_query(cx);
        let filter = &self.automations.filter;
        let mut listed: Vec<_> = self
            .automations
            .list
            .iter()
            .filter(|(automation, last)| listing::listed(automation, last.as_ref(), filter, &query))
            .collect();
        if let Some(sort) = self.automations.sort {
            listed.sort_by(|(a, last_a), (b, last_b)| {
                let order = match sort.column {
                    listing::Column::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    listing::Column::LastRun => {
                        let at = |last: &Option<Run>| last.as_ref().map(|run| run.at);
                        at(last_a).cmp(&at(last_b))
                    }
                };
                if sort.descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
        let rows: Vec<_> = listed
            .into_iter()
            .enumerate()
            .map(|(index, (automation, last))| {
                self.listed_row(index, automation, last.as_ref(), cx)
            })
            .collect();
        let some = !self.automations.list.is_empty();
        let none = (some && rows.is_empty() && (filter.narrows() || !query.is_empty()))
            .then(|| nothing(tr(listing::none_listed(&query)), cx));
        let shown = self.automations.shown.as_ref();
        let form = self.automations.form.as_ref();
        let list = shown.is_none() && form.is_none();
        let content =
            div()
                .id("automations")
                .track_focus(&self.overlay_focus)
                .size_full()
                .flex()
                .flex_col()
                .p_4()
                .gap_1()
                .text_sm()
                .overflow_y_scroll()
                .children(list.then(|| {
                    Self::page_heading(tr("Automations"), self.automations.list.len(), cx)
                }))
                .children((list && some).then(|| self.automations_toolbar(cx)))
                .children(list.then(|| self.automations_actions(cx)))
                .children((list && !some).then(|| Self::template_offer(cx)))
                .children(
                    self.automations
                        .said
                        .clone()
                        .filter(|_| form.is_none())
                        .map(|said| nothing(said, cx)),
                );
        if let Some(form) = form {
            return content
                .child(self.automation_editor(form, cx))
                .into_any_element();
        }
        match shown {
            Some(shown) => content.child(self.runs_view(shown, cx)),
            None => content.children(rows).children(none),
        }
        .into_any_element()
    }
}
