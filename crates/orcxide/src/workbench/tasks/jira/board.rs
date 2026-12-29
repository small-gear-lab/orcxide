// The board of the issues of Jira follows Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/task-page/jira/boards/task-page-jira-board.tsx
//   src/renderer/src/components/task-page/jira/boards/task-page-jira-board-view.tsx
//   src/renderer/src/components/task-page/jira/boards/task-page-jira-board-move.ts
//   src/renderer/src/components/task-page/jira/boards/task-page-jira-board-move-dialog.tsx
//   src/renderer/src/components/task-page/jira/boards/task-page-jira-board-column-order.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The issues of Jira in the columns of the board of their project. A card that is dragged into another column is
//! moved there by a change of status that Jira offers.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;

use crate::github::jira_search::{self, Column, Section, Transition};
use crate::github::new_ticket::Extra;
use crate::github::trackers::{Ticket, Tracker};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::finder::Sought;

/// The width of a column.
const LANE: f32 = 280.0;

/// A card that is being dragged, and the column it came from.
#[derive(Clone)]
struct Card {
    key: String,
    from: String,
}

/// A column that is being dragged.
#[derive(Clone)]
struct Lane {
    key: String,
    name: String,
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(self.key.clone(), cx)
    }
}

impl Render for Lane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(self.name.clone(), cx)
    }
}

fn chip(text: String, cx: &App) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .text_sm()
        .child(text)
}

/// An issue that is on its way into a column, while it has to be asked how.
pub(in crate::workbench) struct Move {
    pub(in crate::workbench) key: String,
    url: String,
    column: String,
    /// Those that lead there; none while they are read.
    pub(in crate::workbench) offered: Option<Vec<Transition>>,
    /// The one that was chosen, with a field for each thing it asks for.
    chosen: Option<(Transition, Fields)>,
    /// The names of those who were chosen for fields of one person, by the key of the field.
    people: BTreeMap<String, String>,
    pub(in crate::workbench) error: Option<SharedString>,
    sending: bool,
}

/// A field for each thing that a change of status asks for.
type Fields = Vec<(Extra, Entity<InputState>)>;

/// The columns in the order the user left them; those that are new go to the end.
fn ordered(mut sections: Vec<Section>, order: &[String]) -> Vec<Section> {
    sections.sort_by_key(|section| {
        order
            .iter()
            .position(|key| *key == section.key)
            .unwrap_or(order.len())
    });
    sections
}

impl Workbench {
    /// The project whose board the issues that are shown are of: the chosen one, or the one they all are of.
    fn jira_project_shown(&self) -> Option<String> {
        if let Some((_, key)) = &self.review.jira.kept.project {
            return Some(key.clone());
        }
        let mut projects = self
            .tasks
            .tickets
            .iter()
            .filter(|ticket| ticket.tracker == Tracker::Jira)
            .filter_map(|ticket| ticket.key.rsplit_once('-'))
            .map(|(project, _)| project);
        let first = projects.next()?;
        projects
            .all(|project| project == first)
            .then(|| first.to_owned())
    }

    /// Read the columns of the board that is shown, once for each project.
    pub(super) fn read_jira_columns(&mut self, cx: &Context<Self>) {
        if !self.review.jira.kept.board {
            return;
        }
        let project = self.jira_project_shown();
        if self.review.jira.columns.as_ref().map(|(of, _)| of) == project.as_ref() {
            return;
        }
        let Some(project) = project else {
            self.review.jira.columns = None;
            return;
        };
        self.review.jira.columns = Some((project.clone(), Vec::new()));
        let env = self.tracker_variables();
        cx.spawn(async move |this, cx| {
            let of = project.clone();
            let found = cx
                .background_spawn(async move { jira_search::columns(&env, &of) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Without a board the statuses stand in for its columns.
                if let Ok(found) = found
                    && this.review.jira.columns.as_ref().map(|(of, _)| of) == Some(&project)
                {
                    this.review.jira.columns = Some((project, found));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The columns as they are shown.
    pub(in crate::workbench) fn jira_sections(&self) -> Vec<Section> {
        let jira = &self.review.jira;
        let columns: &[Column] = jira.columns.as_ref().map_or(&[], |(_, columns)| columns);
        let sections = jira_search::sections(&self.tasks.tickets, columns);
        let order = self
            .jira_project_shown()
            .and_then(|project| jira.kept.columns.get(&project));
        match order {
            Some(order) => ordered(sections, order),
            None => sections,
        }
    }

    /// Put the column `from` where `to` is, for this project.
    pub(in crate::workbench) fn move_jira_column(
        &mut self,
        from: &str,
        to: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.jira_project_shown() else {
            return;
        };
        let mut keys: Vec<String> = self
            .jira_sections()
            .into_iter()
            .map(|section| section.key)
            .collect();
        let place = |key: &str| keys.iter().position(|one| one == key);
        let (Some(at), Some(wanted)) = (place(from), place(to)) else {
            return;
        };
        let moved = keys.remove(at);
        keys.insert(wanted, moved);
        self.review.jira.kept.columns.insert(project, keys);
        self.keep_jira(cx);
        cx.notify();
    }

    /// Ask Jira how the issue `key` gets into the column `into`, and move it when there is one way that needs
    /// nothing more.
    pub(in crate::workbench) fn drop_jira_card(
        &mut self,
        key: &str,
        into: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let sections = self.jira_sections();
        let ticket = self.tasks.tickets.iter().find(|one| one.key == key);
        let (Some(ticket), Some(section)) =
            (ticket, sections.into_iter().find(|one| one.key == into))
        else {
            return;
        };
        if section.tickets.iter().any(|one| one.key == key) {
            return;
        }
        self.review.jira.moving = Some(Move {
            key: key.to_owned(),
            url: ticket.url.clone(),
            column: section.name.clone(),
            offered: None,
            chosen: None,
            people: BTreeMap::new(),
            error: None,
            sending: false,
        });
        self.ask_jira_transitions(section, window, cx);
    }

    fn ask_jira_transitions(&self, section: Section, window: &Window, cx: &mut Context<Self>) {
        let Some(moving) = &self.review.jira.moving else {
            return;
        };
        let key = moving.key.clone();
        let env = self.tracker_variables();
        let asked = key.clone();
        let asking = cx.background_spawn(async move { jira_search::transitions(&env, &asked) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(moving) = &mut this.review.jira.moving else {
                    return;
                };
                if moving.key != key {
                    return;
                }
                match found {
                    Err(error) => moving.error = Some(error.into()),
                    Ok(found) => {
                        let offered = jira_search::into_section(found, &section);
                        if offered.is_empty() {
                            moving.error = Some(
                                trf(
                                    "No status change to {} is available for {}.",
                                    &[&moving.column, &key],
                                )
                                .into(),
                            );
                        }
                        let only = (offered.len() == 1).then(|| offered[0].clone());
                        moving.offered = Some(offered);
                        if let Some(only) = only {
                            this.choose_jira_transition(only, window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::workbench) fn choose_jira_transition(
        &mut self,
        transition: Transition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let needs = !transition.required.is_empty() || !transition.unsupported.is_empty();
        let inputs = transition
            .required
            .iter()
            .map(|field| {
                // The values Jira offers are shown as what can be typed.
                let allowed: Vec<&str> =
                    field.allowed.iter().map(|one| one.name.as_str()).collect();
                let hint = if allowed.is_empty() {
                    field.name.clone()
                } else {
                    format!("{}: {}", field.name, allowed.join(", "))
                };
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
                (field.clone(), input)
            })
            .collect();
        if let Some(moving) = &mut self.review.jira.moving {
            moving.chosen = Some((transition, inputs));
            moving.error = None;
        }
        if !needs {
            self.send_jira_transition(window, cx);
        }
        cx.notify();
    }

    pub(in crate::workbench) fn send_jira_transition(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(moving) = &mut self.review.jira.moving else {
            return;
        };
        let Some((transition, inputs)) = &moving.chosen else {
            return;
        };
        if moving.sending || !transition.unsupported.is_empty() {
            return;
        }
        let (key, id) = (moving.key.clone(), transition.id.clone());
        let fields: Vec<(Extra, String)> = inputs
            .iter()
            .map(|(field, input)| (field.clone(), input.read(cx).value().to_string()))
            .collect();
        moving.sending = true;
        let env = self.tracker_variables();
        let sending =
            cx.background_spawn(async move { jira_search::transition(&env, &key, &id, &fields) });
        cx.spawn_in(window, async move |this, cx| {
            let done = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(()) => {
                        this.review.jira.moving = None;
                        this.ask_trackers(window, cx);
                    }
                    Err(error) => {
                        if let Some(moving) = &mut this.review.jira.moving {
                            moving.sending = false;
                            moving.error =
                                Some(format!("{} {error}", tr("Failed to change status.")).into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The question how an issue gets into the column it was dropped on.
    pub(in crate::workbench) fn jira_move_view(
        &self,
        cx: &Context<Self>,
    ) -> Option<(String, AnyElement)> {
        let moving = self.review.jira.moving.as_ref()?;
        // One way that needs nothing is taken without a question.
        let title = trf("Move {} to {}", &[&moving.key, &moving.column]);
        let muted = cx.theme().muted_foreground;
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_color(muted).child(tr(
                "Jira controls which status changes are available and which fields they require.",
            )));
        if moving.offered.is_none() && moving.error.is_none() {
            content = content.child(tr("Loading status changes…"));
        }
        content = content.children(moving.error.clone().map(|error| {
            div()
                .debug_selector(|| "jira-move-error".to_owned())
                .text_color(cx.theme().danger)
                .child(error)
        }));
        match (&moving.chosen, &moving.offered) {
            (None, Some(offered)) if !offered.is_empty() => {
                content = content.child(tr("Choose a status change:")).children(
                    offered.iter().enumerate().map(|(number, transition)| {
                        let transition = transition.clone();
                        button(
                            ("jira-transition", number),
                            transition.name.clone(),
                            false,
                            cx,
                        )
                        .debug_selector(move || format!("jira-transition-{number}"))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.choose_jira_transition(transition.clone(), window, cx);
                            },
                        ))
                    }),
                );
            }
            (Some((transition, inputs)), _) if !transition.unsupported.is_empty() => {
                let _ = inputs;
                content = content.child(trf(
                    "Jira requires fields orcxide cannot collect yet: {}.",
                    &[&transition.unsupported.join(", ")],
                ));
            }
            (Some((_, inputs)), _) if !inputs.is_empty() => {
                content = content
                    .children(inputs.iter().enumerate().map(|(number, (field, input))| {
                        let room = div().flex().flex_col().child(field.name.clone());
                        if field.takes_person() {
                            room.child(self.mover(moving, number, field, input, cx))
                        } else {
                            room.child(Input::new(input))
                        }
                    }))
                    .child(
                        button("jira-move-send", tr("Move"), true, cx)
                            .debug_selector(|| "jira-move-send".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_jira_transition(window, cx);
                            })),
                    );
            }
            _ => {}
        }
        let url = moving.url.clone();
        content = content.child(
            div()
                .flex()
                .gap_2()
                .child(
                    button("jira-move-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.review.jira.moving = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    button("jira-move-open", tr("Open in Jira"), false, cx)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                ),
        );
        Some((title, content.into_any_element()))
    }

    /// The button that searches for who fills a field of one person, with the list while it is open.
    fn mover(
        &self,
        moving: &Move,
        number: usize,
        field: &Extra,
        input: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> Div {
        let sought = Sought::Mover {
            key: moving.key.clone(),
            field: field.key.clone(),
        };
        let shown = (moving.people.get(&field.key).cloned())
            .unwrap_or_else(|| trf("Select {}", &[&field.name]));
        let list = (self.review.finder.as_ref()).filter(|finder| finder.sought == sought);
        let list = list.map(|finder| {
            let (input, key) = (input.clone(), field.key.clone());
            Self::finder_view(
                finder,
                Vec::new(),
                move |this, chosen, window, cx| {
                    let id = chosen.id.clone();
                    input.update(cx, |input, cx| input.set_value(id, window, cx));
                    if let Some(moving) = &mut this.review.jira.moving {
                        moving.people.insert(key.clone(), chosen.name.clone());
                    }
                },
                cx,
            )
        });
        let open = button(("jira-mover", number), shown, false, cx)
            .debug_selector(move || format!("jira-mover-{number}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_finder(sought.clone(), window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(open)
            .children(list.map(Styled::w_full))
    }

    /// Move the column `key` one place to the side.
    fn step_jira_column(&mut self, key: &str, right: bool, cx: &mut Context<Self>) {
        let keys: Vec<String> = (self.jira_sections().into_iter())
            .map(|section| section.key)
            .collect();
        let at = keys.iter().position(|one| one == key);
        let beside = at.and_then(|at| {
            let beside = if right {
                at.checked_add(1)
            } else {
                at.checked_sub(1)
            };
            keys.get(beside?)
        });
        if let Some(beside) = beside {
            self.move_jira_column(key, beside, cx);
        }
    }

    fn jira_card(ticket: &Ticket, column: &str, cx: &Context<Self>) -> Stateful<Div> {
        let card = Card {
            key: ticket.key.clone(),
            from: column.to_owned(),
        };
        let key = ticket.key.clone();
        let (open, work, url) = (ticket.key.clone(), ticket.clone(), ticket.url.clone());
        div()
            .id(SharedString::from(format!("jira-card-{key}")))
            .debug_selector(move || format!("jira-card-{key}"))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .cursor_pointer()
            .on_drag(card, |card, _, _, cx| cx.new(|_| card.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_ticket(Tracker::Jira, open.clone(), window, cx);
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} · {}", ticket.key, ticket.state)),
            )
            .child(div().child(ticket.title.clone()))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(
                        Button::new("card-work")
                            .ghost()
                            .xsmall()
                            .label(tr("Start workspace"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.work_on_ticket(work.clone(), window, cx);
                            })),
                    )
                    .child(
                        Button::new("card-open")
                            .ghost()
                            .xsmall()
                            .label(tr("Open in Jira"))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.open_url(&url);
                            }),
                    ),
            )
    }

    /// The columns side by side.
    pub(in crate::workbench) fn jira_board(&self, cx: &Context<Self>) -> Div {
        let lanes = self.jira_sections().into_iter().enumerate();
        let lanes = lanes.map(|(number, section)| {
            let dragged = Lane {
                key: section.key.clone(),
                name: section.name.clone(),
            };
            let (dropped, lane) = (section.key.clone(), section.key.clone());
            let stepped = section.key.clone();
            let empty = section.tickets.is_empty().then(|| {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("No issues"))
            });
            div()
                // By its column, as is its title, so that the focus goes along when it is moved.
                .id(SharedString::from(format!("jira-lane-{}", section.key)))
                .debug_selector(move || format!("jira-lane-{number}"))
                .w(px(LANE))
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .drag_over::<Card>(|style, _, _, cx| style.border_color(cx.theme().ring))
                .drag_over::<Lane>(|style, _, _, cx| style.border_color(cx.theme().ring))
                .on_drop(cx.listener(move |this, card: &Card, window, cx| {
                    if card.from != dropped {
                        this.drop_jira_card(&card.key, &dropped, window, cx);
                    }
                }))
                .on_drop(cx.listener(move |this, moved: &Lane, _, cx| {
                    this.move_jira_column(&moved.key, &lane, cx);
                }))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "jira-lane-title-{}",
                            section.key
                        )))
                        .debug_selector(move || format!("jira-lane-title-{number}"))
                        .focusable()
                        .tab_index(0)
                        .focus_visible(|title| title.bg(cx.theme().accent))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                            let right = match event.keystroke.key.as_str() {
                                "left" => false,
                                "right" => true,
                                _ => return,
                            };
                            cx.stop_propagation();
                            this.step_jira_column(&stepped, right, cx);
                        }))
                        .flex()
                        .justify_between()
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_move()
                        .on_drag(dragged, |lane, _, _, cx| cx.new(|_| lane.clone()))
                        .child(section.name.clone())
                        .child(section.tickets.len().to_string()),
                )
                .children(
                    section
                        .tickets
                        .iter()
                        .map(|ticket| Self::jira_card(ticket, &section.key, cx)),
                )
                .children(empty)
        });
        div().child(
            div()
                .id("jira-board")
                .flex()
                .gap_2()
                .items_start()
                .overflow_x_scroll()
                .when(self.review.jira.moving.is_some(), |board| {
                    board.opacity(0.7)
                })
                .children(lanes),
        )
    }
}
