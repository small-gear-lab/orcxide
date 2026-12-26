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
    search: Option<(Entity<InputState>, Subscription)>,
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
    Ok(store
        .automations()?
        .into_iter()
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
    let (paused, waits) = (automation.paused, automation.once.is_some());
    let word = if paused { "Resume" } else { "Pause" };
    let was = automation.clone();
    // A wait is not changed: it is cancelled, and the bot makes another.
    let menu = if waits {
        menu
    } else {
        menu.item(entry(workbench, "Edit", move |this, window, cx| {
            this.edit_automation(Some(was.clone()), window, cx);
        }))
    };
    menu.item(entry(workbench, "Run now", move |_, window, cx| {
        Workbench::automation("run", run.clone(), window, cx);
    }))
    .item(entry(workbench, word, move |this, _, cx| {
        this.pause_listed(&name, !paused, cx);
    }))
    .separator()
    .item(entry(
        workbench,
        if waits { "Cancel waiting" } else { "Delete" },
        move |this, window, cx| this.ask_listed_deletion(gone.clone(), waits, window, cx),
    ))
}

impl Workbench {
    pub(super) fn toggle_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Automations);
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay == Some(Overlay::Automations) {
            self.read_automations();
            self.automations.shown = None;
            if self.automations.search.is_none() {
                let input =
                    cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search automations")));
                let changes = cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                });
                self.automations.search = Some((input, changes));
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
    fn ask_listed_deletion(
        &mut self,
        name: String,
        waits: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A wait that is cancelled never wakes its bot: it is always asked.
        if !waits && !self.prefs.confirmations.automations {
            self.delete_listed(&name, cx);
            return;
        }
        let title = if waits {
            trf("Cancel waiting for {}?", &[&name])
        } else {
            trf("Delete {}?", &[&name])
        };
        let lines = vec![Line::Warning(tr("Deletes its run history.").to_owned())];
        let (id, label) = if waits {
            ("cancel-wait", "Cancel waiting")
        } else {
            ("delete-automation", "Delete")
        };
        let gone = Choice::new(id, label, true, move |this, _, cx| {
            this.delete_listed(&name, cx);
        });
        let ticket = self.next_id();
        let mut confirmation = Confirmation::new(title, lines, vec![gone], ticket, cx);
        if !waits {
            confirmation = confirmation.skippable("confirmations.automations");
        }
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

    /// The search field and the choices of the filters.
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
        let choose = agents.len() > 1 || filter.agent.is_some();
        let agents = agents.into_iter().filter(|_| choose).enumerate();
        let agents = agents.map(|(at, agent)| {
            let on = filter.agent.as_deref() == Some(agent);
            let chosen = agent.to_owned();
            button(("agent-filter", at), agent.to_owned(), on, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    let filter = &mut this.automations.filter;
                    filter.agent = (filter.agent.as_ref() != Some(&chosen)).then(|| chosen.clone());
                    cx.notify();
                },
            ))
        });
        let label = |text: &'static str| {
            div()
                .text_color(cx.theme().muted_foreground)
                .child(tr(text))
        };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(self.automation_search())
            .child(label("Status"))
            .children(statuses)
            .child(label("Last run"))
            .children(lasts)
            .children(agents)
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
        let rows: Vec<_> = self
            .automations
            .list
            .iter()
            .filter(|(automation, last)| listing::listed(automation, last.as_ref(), filter, &query))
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
        let content = div()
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
                    .relative()
                    .child(self.tour_anchor(TourTarget::AutomationsHeading))
            }))
            .children((list && some).then(|| self.automations_toolbar(cx)))
            .children(list.then(|| {
                div().flex().flex_none().child(
                    button("add-automation", tr("New automation"), false, cx)
                        .debug_selector(|| "add-automation".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.edit_automation(None, window, cx);
                        })),
                )
            }))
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
