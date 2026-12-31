// The page of the automations, its rows and the menu of a row follow Orca (https://github.com/stablyai/orca),
// commit 544803b9c3fb:
//   src/renderer/src/components/automations/listing/AutomationsListPanel.tsx
//   src/renderer/src/components/automations/listing/AutomationListLocalRow.tsx
//   src/renderer/src/components/automations/listing/AutomationListSearchField.tsx
//   src/renderer/src/components/automations/authoring/AutomationDeleteDialogs.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The automations, as `orcxide automation` keeps them: what is due when, and how the last run ended.

mod detail;
mod editor;
mod filters;
mod keys;
mod listing;
mod places;
mod runs;
mod table;
#[cfg(test)]
mod tests;
pub(super) mod words;

pub(super) use editor::CONTEXT as EDITOR_CONTEXT;

use std::path::Path;

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;

use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::page::nothing;
use super::sidebar_menu::entry;
use super::tours::TourTarget;
use super::{Overlay, Workbench};
use crate::automations::{Automation, Run, Store};
use crate::cli::automation::run as command;
use crate::i18n::{tr, trf};
pub(super) use places::Place;

#[derive(Default)]
pub(super) struct Automations {
    /// Each with its newest run.
    list: Vec<(Automation, Option<Run>)>,
    said: Option<SharedString>,
    /// The runs of one of them, shown in place of the list.
    shown: Option<runs::Shown>,
    /// The prompt on the page of one of them is shown whole.
    prompt_open: bool,
    filter: listing::Filter,
    /// The section of the filter menu that is open, and what its agents are sought by.
    filtering: Option<filters::Section>,
    agent_search: Option<(Entity<InputState>, Subscription)>,
    sort: Option<listing::Sort>,
    search: Option<(Entity<InputState>, Subscription)>,
    /// The row that the arrows are on, in the list and among the runs.
    cursor: Option<String>,
    run_cursor: Option<(String, String)>,
    /// The page is to scroll to that row.
    follow: Rc<Cell<bool>>,
    scroll: ScrollHandle,
    /// That of the list of all runs.
    run_search: Option<(Entity<InputState>, Subscription)>,
    run_status: runs::Which,
    /// The editor of one, shown in place of the list.
    form: Option<editor::Form>,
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
    /// The field that "Search this page" goes to.
    pub(super) fn automations_search(&self) -> Option<Entity<InputState>> {
        let search = self.automations.search.as_ref();
        search.map(|(input, _)| input.clone())
    }

    pub(super) fn toggle_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Automations);
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay == Some(Overlay::Automations) {
            self.read_automations();
            self.automations.shown = None;
            self.automations.cursor = None;
            self.automations.run_cursor = None;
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
                self.automations.agent_search = Some(field(tr("Search agents..."), window, cx));
            }
        }
    }

    fn read_automations(&mut self) {
        let shown = self.automations.shown.take();
        let shown = shown.and_then(|shown| {
            let mut read = runs::read(self.bots.automations.as_ref(), shown.of, None).ok()?;
            read.listed = shown.listed;
            Some(read)
        });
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
        self.forget_automation_places(name);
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

    /// The tabs of the page, the reload button and the way to a new one.
    fn automations_heading(&self, cx: &Context<Self>) -> Div {
        let runs = self.automations.shown.is_some();
        let tab = |id: &'static str, label: String, current: bool| {
            button(id, label, current, cx)
                .debug_selector(move || id.to_owned())
                .font_weight(FontWeight::SEMIBOLD)
        };
        let listed = format!("{} {}", tr("Automations"), self.automations.list.len());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                tab("automations-tab", listed, !runs).on_click(cx.listener(|this, _, _, cx| {
                    this.automations.shown = None;
                    this.read_automations();
                    cx.notify();
                })),
            )
            .child(
                div()
                    .relative()
                    .child(
                        tab("all-runs", tr("Runs").to_owned(), runs)
                            .on_click(cx.listener(|this, _, _, cx| this.show_runs(None, None, cx))),
                    )
                    .child(self.tour_anchor(TourTarget::AutomationRuns)),
            )
            .child(div().flex_1())
            .child(
                Button::new("refresh-automations")
                    .debug_selector(|| "refresh-automations".to_owned())
                    .icon(IconName::RefreshCw)
                    .ghost()
                    .xsmall()
                    .tooltip(tr("Refresh automations"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.read_automations();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .relative()
                    .child(
                        button("add-automation", tr("New Automation"), true, cx)
                            .debug_selector(|| "add-automation".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit_automation(None, window, cx);
                            })),
                    )
                    .child(self.tour_anchor(TourTarget::AutomationAdd)),
            )
    }

    /// The filter menu and the search field, above the chips of what narrows the list.
    fn automations_toolbar(&self, cx: &Context<Self>) -> [Option<Div>; 2] {
        let too_long = self.automation_query(cx).len() > listing::QUERY;
        let long = too_long.then(|| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Search text is too long — list is unfiltered"))
        });
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(self.automation_filter_menu(cx))
            .children(self.automation_search())
            .children(long);
        [Some(bar), self.automation_filter_chips(cx)]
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

    /// The automations that the list shows, in its order.
    fn listed_automations(&self, cx: &App) -> Vec<&(Automation, Option<Run>)> {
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
        listed
    }

    pub(super) fn automations_view(&self, cx: &Context<Self>) -> AnyElement {
        let query = self.automation_query(cx);
        let filter = &self.automations.filter;
        let listed = self.listed_automations(cx);
        let now = Timestamp::now().as_second();
        let rows: Vec<_> = listed
            .into_iter()
            .enumerate()
            .map(|(index, (automation, last))| {
                self.listed_row(index, automation, last.as_ref(), now, cx)
            })
            .collect();
        let some = !self.automations.list.is_empty();
        let none = (some && rows.is_empty() && (filter.narrows() || !query.is_empty()))
            .then(|| nothing(tr(listing::none_listed(&query)), cx));
        let shown = self.automations.shown.as_ref();
        let list = shown.is_none();
        let header = (!rows.is_empty()).then(|| self.automations_header(cx));
        let content = div()
            .id("automations")
            .map(|page| Self::searched_page(page, cx))
            .map(|page| Self::automation_keys(page, cx))
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_1()
            .text_sm()
            .overflow_y_scroll()
            .track_scroll(&self.automations.scroll)
            .child(self.automations_heading(cx))
            .children(
                (list && some)
                    .then(|| self.automations_toolbar(cx))
                    .into_iter()
                    .flatten()
                    .flatten(),
            )
            .children((list && !some).then(|| Self::template_offer(cx)))
            .children(self.automations.said.clone().map(|said| nothing(said, cx)));
        match shown {
            Some(shown) => content.child(self.runs_view(shown, cx)),
            None => content.children(header).children(rows).children(none),
        }
        .into_any_element()
    }
}
