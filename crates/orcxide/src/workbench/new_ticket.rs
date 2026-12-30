//! The form of a new issue of Linear or Jira, in place of the list.
//!
//! The fields and the words follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/creation/IssueDialog.tsx` and
//! `src/renderer/src/components/task-page/jira/creation/IssueDialog.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::finder::Sought;
use super::tasks::linear::Opened;
use super::write::Field;
use crate::github::new_ticket::{self, Draft, Extra, Options};
use crate::github::ticket_text;
use crate::github::tickets::{Choice, PRIORITIES};
use crate::github::trackers::Tracker;
use crate::i18n::{tr, trf};
use orcxide_core::source_ai::ActionId;

/// The new issue that is being written.
pub(super) struct NewTicket {
    pub(super) tracker: Tracker,
    pub(super) options: Option<Options>,
    /// What was chosen; the texts stay in their fields.
    pub(super) draft: Draft,
    problem: Option<SharedString>,
    sending: bool,
    /// The title that is being generated from the description.
    generating: Option<Stop>,
    /// Why no title was generated.
    untitled: Option<SharedString>,
    /// The names of the people who were chosen, by the field; the assignee's is by `assignee`.
    names: HashMap<String, String>,
    /// Counts the changes of the title: one that was typed meanwhile stays.
    typed: u64,
    /// Tells the last question about the choices from those before.
    ticket: u64,
}

/// Kills the agent that writes a title when it is dropped: the draft that it was asked for is gone.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// What a choice of the form sets.
#[derive(Debug, Clone)]
enum Pick {
    Place(String),
    Kind(String),
    State(Option<String>),
    Assignee(Option<String>),
    Priority(u8),
    Project(Option<String>),
    Label(String),
    Extra(String, String),
}

/// The values of a list in which commas part them, with `one` put in or taken out.
fn toggled(list: &str, one: &str) -> String {
    let mut all: Vec<&str> = list.split(',').filter(|part| !part.is_empty()).collect();
    if all.contains(&one) {
        all.retain(|part| *part != one);
    } else {
        all.push(one);
    }
    all.join(",")
}

impl Workbench {
    /// Start to write a new issue of a tracker. One of Linear starts in the project that is open, and in its team, as
    /// in Orca.
    pub(super) fn new_ticket(
        &mut self,
        tracker: Tracker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = match self.review.linear.open.last() {
            Some(Opened::Project(project)) if tracker == Tracker::Linear => Some(project.clone()),
            _ => None,
        };
        let title = Field::NewTicketTitle(tracker.name());
        if !self.review.lines.contains_key(&title) {
            let said = match tracker {
                Tracker::Linear => tr("Issue title"),
                Tracker::Jira => tr("Short summary"),
            };
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(said));
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(new) = &mut this.review.new_ticket
                {
                    new.typed += 1;
                }
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.create_ticket(window, cx);
                }
            })
            .detach();
            self.review.lines.insert(title.clone(), input);
        }
        let body = Field::NewTicketBody(tracker.name());
        self.review.texts.entry(body).or_insert_with(|| {
            let said = match tracker {
                Tracker::Linear => tr("Add description..."),
                Tracker::Jira => tr("What's going on?"),
            };
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(4, 12)
                    .placeholder(said)
            });
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    // The title would be of what is no longer written.
                    this.stop_title(cx);
                }
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.create_ticket(window, cx);
                }
            })
            .detach();
            input
        });
        if let Some(input) = self.review.lines.get(&title) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.review.said = None;
        self.review.form = None;
        self.review.open = None;
        self.review.ticket = None;
        self.review.linear_form = None;
        self.review.finder = None;
        self.review.new_ticket = Some(NewTicket {
            tracker,
            options: None,
            draft: Draft {
                project: project.as_ref().map(|project| project.id.clone()),
                ..Draft::default()
            },
            problem: None,
            sending: false,
            generating: None,
            untitled: None,
            names: project
                .iter()
                .map(|project| ("project".to_owned(), project.name.clone()))
                .collect(),
            typed: 0,
            ticket: 0,
        });
        let team = project.map(|project| project.team);
        // One of Jira starts in the default project of the repository that is shown.
        let place = match tracker {
            Tracker::Linear => team.filter(|team| !team.is_empty()),
            Tracker::Jira => self.jira_project().map(|(_, key)| key),
        };
        self.read_options(place, None, window, cx);
    }

    /// Ask what can be chosen in a team or project.
    fn read_options(
        &mut self,
        place: Option<String>,
        kind: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let ticket = self.next_id();
        let env = self.tracker_variables();
        let Some(new) = &mut self.review.new_ticket else {
            return;
        };
        new.ticket = ticket;
        new.problem = Some(tr("Asking…").into());
        let tracker = new.tracker;
        cx.notify();
        let asking = cx.background_spawn(async move {
            new_ticket::options(tracker, place.as_deref(), kind.as_deref(), &env)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let new = this.review.new_ticket.as_mut();
                let Some(new) = new.filter(|new| new.ticket == ticket) else {
                    return;
                };
                match found {
                    Ok(mut options) => {
                        new.problem = None;
                        // The project the issue was started in may not be among those that are listed.
                        if let (Some(id), Some(name)) =
                            (&new.draft.project, new.names.get("project"))
                            && !options.projects.iter().any(|one| one.id == *id)
                        {
                            options.projects.push(Choice {
                                id: id.clone(),
                                name: name.clone(),
                            });
                        }
                        let extras: Vec<(String, String)> = options
                            .extras
                            .iter()
                            .map(|extra| (extra.key.clone(), extra.placeholder()))
                            .collect();
                        new.options = Some(options);
                        for (key, said) in extras {
                            let input = this.line_field(Field::NewTicketExtra(key), window, cx);
                            input.update(cx, |input, cx| {
                                input.set_placeholder(said, window, cx);
                            });
                        }
                    }
                    Err(error) => new.problem = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(&mut self, pick: Pick, window: &Window, cx: &mut Context<Self>) {
        let Some(new) = &mut self.review.new_ticket else {
            return;
        };
        if matches!(pick, Pick::Place(_) | Pick::Kind(_)) {
            new.generating = None;
            new.untitled = None;
        }
        let draft = &mut new.draft;
        match pick {
            Pick::Place(place) => {
                // What was chosen is of the team or project before.
                *draft = Draft::default();
                new.names.clear();
                self.review.finder = None;
                return self.read_options(Some(place), None, window, cx);
            }
            Pick::Kind(kind) => {
                draft.extras.clear();
                new.names.retain(|field, _| field == "assignee");
                self.review.finder = None;
                let place = new.options.as_ref().map(|options| options.place.clone());
                return self.read_options(place, Some(kind), window, cx);
            }
            Pick::State(state) => draft.state = state,
            Pick::Assignee(person) => draft.assignee = person,
            Pick::Priority(priority) => draft.priority = priority,
            Pick::Project(project) => draft.project = project,
            Pick::Label(label) => {
                if draft.labels.contains(&label) {
                    draft.labels.retain(|one| *one != label);
                } else {
                    draft.labels.push(label);
                }
            }
            Pick::Extra(key, value) => {
                draft.extras.insert(key, value);
            }
        }
        cx.notify();
    }

    pub(super) fn create_ticket(&mut self, window: &Window, cx: &mut Context<Self>) {
        let env = self.tracker_variables();
        let Some(new) = &self.review.new_ticket else {
            return;
        };
        let (Some(options), false) = (new.options.clone(), new.sending) else {
            return;
        };
        let tracker = new.tracker;
        let mut draft = new.draft.clone();
        let line = |field: &Field| {
            let input = self.review.lines.get(field);
            input.map_or_default(|input| input.read(cx).value().to_string())
        };
        draft.title = line(&Field::NewTicketTitle(tracker.name()));
        let body = self.review.texts.get(&Field::NewTicketBody(tracker.name()));
        draft.description = body.map_or_default(|body| body.read(cx).value().to_string());
        for extra in &options.extras {
            if extra.allowed.is_empty() && !extra.takes_person() {
                let typed = line(&Field::NewTicketExtra(extra.key.clone()));
                draft.extras.insert(extra.key.clone(), typed);
            }
        }
        if let Some(new) = &mut self.review.new_ticket {
            new.sending = true;
            new.problem = Some(tr("Creating…").into());
        }
        cx.notify();
        let sending =
            cx.background_spawn(async move { new_ticket::create(tracker, &options, &draft, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let made = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.ticket_created(tracker, made, window, cx);
            });
        })
        .detach();
    }

    fn ticket_created(
        &mut self,
        tracker: Tracker,
        made: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.review.new_ticket.as_mut();
        let shown = shown.filter(|new| new.tracker == tracker);
        let key = match made {
            Ok(key) => key,
            Err(error) => {
                if let Some(new) = shown {
                    new.sending = false;
                    new.problem = Some(error.into());
                }
                return cx.notify();
            }
        };
        let waited = shown.is_some();
        for (field, input) in &self.review.lines {
            let mine = *field == Field::NewTicketTitle(tracker.name())
                || matches!(field, Field::NewTicketExtra(_));
            if mine {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        if let Some(body) = self.review.texts.get(&Field::NewTicketBody(tracker.name())) {
            body.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.ask_trackers(window, cx);
        // Whoever has left the form is not taken to the issue.
        if waited {
            self.review.new_ticket = None;
            self.open_ticket(tracker, key.clone(), window, cx);
        }
        self.review.said = Some(trf("Created {}", &[&key]).into());
        cx.notify();
    }

    pub(super) fn stop_title(&mut self, cx: &mut Context<Self>) {
        if let Some(new) = &mut self.review.new_ticket {
            new.generating = None;
            new.untitled = None;
            cx.notify();
        }
    }

    /// Ask an agent for a title of what the description says.
    pub(super) fn generate_title(&mut self, window: &Window, cx: &mut Context<Self>) {
        let writer = self.writer(ActionId::BranchName, None);
        let Some(new) = &self.review.new_ticket else {
            return;
        };
        let Some(options) = &new.options else {
            return;
        };
        let body = self.written(&Field::NewTicketBody(new.tracker.name()), cx);
        if body.trim().is_empty() || new.generating.is_some() || new.sending {
            return;
        }
        // The name of the project, without the key that the chooser shows before it.
        let project = Self::name_of(&options.places, Some(&options.place), "");
        let project = project
            .split_once(" — ")
            .map_or(project.as_str(), |(_, name)| name);
        let kind = Self::name_of(&options.kinds, Some(&options.kind), "");
        let prompt = ticket_text::jira_summary_prompt(&body, project, &kind);
        let title = Field::NewTicketTitle(new.tracker.name());
        let (before, typed) = (self.written(&title, cx), new.typed);
        let stop = Arc::new(AtomicBool::new(false));
        let raised = stop.clone();
        if let Some(new) = &mut self.review.new_ticket {
            new.generating = Some(Stop(stop.clone()));
            new.untitled = None;
        }
        cx.notify();
        let asking = cx.background_spawn(async move {
            let home = std::env::var_os("HOME").map_or_default(PathBuf::from);
            writer.ask_unless(&home, &prompt, Some(&raised))
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let new = this.review.new_ticket.as_mut();
                let Some(new) = new.filter(|new| {
                    let asked = new.generating.as_ref();
                    asked.is_some_and(|asked| Arc::ptr_eq(&asked.0, &stop))
                }) else {
                    return;
                };
                new.generating = None;
                let summary = answer.map(|answer| ticket_text::jira_summary(&answer));
                let failed = match summary {
                    Ok(summary) if summary.is_empty() => {
                        tr("Generated summary was empty after sanitization.").to_owned()
                    }
                    Ok(summary) => {
                        if new.typed == typed
                            && this.written(&title, cx) == before
                            && let Some(input) = this.review.lines.get(&title)
                        {
                            input.update(cx, |input, cx| input.set_value(summary, window, cx));
                        }
                        return cx.notify();
                    }
                    Err(error) => error,
                };
                if let Some(new) = &mut this.review.new_ticket {
                    new.untitled = Some(failed.into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The button beside the title that generates it from the description, or stops that.
    fn title_button(new: &NewTicket, cx: &Context<Self>) -> Stateful<Div> {
        if new.generating.is_some() {
            return button(
                "new-ticket-stop-title",
                tr("Stop generating title"),
                false,
                cx,
            )
            .debug_selector(|| "new-ticket-stop-title".to_owned())
            .on_click(cx.listener(|this, _, _, cx| this.stop_title(cx)));
        }
        button(
            "new-ticket-title",
            tr("Generate title from description"),
            false,
            cx,
        )
        .debug_selector(|| "new-ticket-title".to_owned())
        .on_click(cx.listener(|this, _, window, cx| this.generate_title(window, cx)))
    }

    fn close_new_ticket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.new_ticket = None;
        self.review.said = None;
        self.focus_active(window, cx);
    }

    /// A choice as a button whose menu has the values.
    pub(super) fn chooser<P: Clone + 'static>(
        id: impl Into<SharedString>,
        name: &str,
        now: String,
        choices: Vec<(String, bool, P)>,
        pick_one: fn(&mut Self, P, &Window, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Div {
        let workbench = cx.weak_entity();
        let id: SharedString = id.into();
        let selector = id.clone();
        let chooser = Button::new(id)
            .debug_selector(move || selector.to_string())
            .label(now)
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                choices.iter().fold(menu, |menu, (label, checked, pick)| {
                    let (workbench, pick) = (workbench.clone(), pick.clone());
                    let item = PopupMenuItem::new(label.clone()).checked(*checked);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            pick_one(this, pick.clone(), window, cx);
                        });
                    }))
                })
            });
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(name.to_owned()),
            )
            .child(chooser)
    }

    /// The name of the one with `id`, or `absent`.
    fn name_of(all: &[Choice], id: Option<&str>, absent: &str) -> String {
        all.iter()
            .find(|one| Some(one.id.as_str()) == id)
            .map_or_else(|| absent.to_owned(), |one| one.name.clone())
    }

    /// A chooser of one value of `all`, with `absent` for none of them.
    fn optional(
        id: &'static str,
        name: &str,
        all: &[Choice],
        now: Option<&str>,
        absent: &str,
        to: fn(Option<String>) -> Pick,
        cx: &Context<Self>,
    ) -> Div {
        let none = (absent.to_owned(), now.is_none(), to(None));
        let choices = std::iter::once(none)
            .chain(all.iter().map(|one| {
                let checked = now == Some(one.id.as_str());
                (one.name.clone(), checked, to(Some(one.id.clone())))
            }))
            .collect();
        let shown = Self::name_of(all, now, absent);
        Self::chooser(id, name, shown, choices, Self::pick, cx)
    }

    /// The team or project, and in Jira the issue type.
    fn placed(tracker: Tracker, options: &Options, cx: &Context<Self>) -> Div {
        let of = |all: &[Choice], now: &str, to: fn(String) -> Pick| {
            all.iter()
                .map(|one| (one.name.clone(), one.id == now, to(one.id.clone())))
                .collect::<Vec<_>>()
        };
        let linear = tracker == Tracker::Linear;
        let place = Self::chooser(
            "new-ticket-place",
            if linear { tr("Team") } else { tr("Project") },
            Self::name_of(&options.places, Some(&options.place), ""),
            of(&options.places, &options.place, Pick::Place),
            Self::pick,
            cx,
        );
        let kind = (!linear).then(|| {
            Self::chooser(
                "new-ticket-kind",
                tr("Issue type"),
                Self::name_of(&options.kinds, Some(&options.kind), ""),
                of(&options.kinds, &options.kind, Pick::Kind),
                Self::pick,
                cx,
            )
        });
        div().flex().flex_wrap().gap_3().child(place).children(kind)
    }

    /// A button of the person who fills `field`, the assignee without one, and the list to search for another.
    fn person(
        &self,
        new: &NewTicket,
        options: &Options,
        field: Option<&str>,
        name: &str,
        cx: &Context<Self>,
    ) -> Div {
        let absent = if field.is_none() {
            tr("Automatic").to_owned()
        } else {
            trf("Select {}", &[name])
        };
        let by = field.unwrap_or("assignee").to_owned();
        let shown = new.names.get(&by).cloned().unwrap_or(absent);
        let sought = Sought::Person {
            project: options.place.clone(),
            field: field.map(str::to_owned),
        };
        let list = (self.review.finder.as_ref()).filter(|finder| finder.sought == sought);
        let list = list.map(|finder| {
            // Without a name, the assignee is left to Jira.
            let mut fixed = Vec::new();
            if field.is_none() {
                fixed.push(Choice {
                    id: String::new(),
                    name: tr("Automatic").to_owned(),
                });
                fixed.extend(options.me.iter().map(|me| Choice {
                    id: me.id.clone(),
                    name: trf("Assign to me ({})", &[&me.name]),
                }));
            }
            let field = field.map(str::to_owned);
            let me = options.me.clone();
            Self::finder_view(
                finder,
                fixed,
                move |this, chosen, _, _| this.pick_person(field.as_deref(), chosen, me.as_ref()),
                cx,
            )
        });
        let id = format!("new-ticket-person-{by}");
        let selector = id.clone();
        let open = button(SharedString::from(id), shown, false, cx)
            .debug_selector(move || selector)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_finder(sought.clone(), window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(name.to_owned()),
            )
            .child(div().flex().child(open))
            .children(list)
    }

    fn pick_person(&mut self, field: Option<&str>, chosen: &Choice, me: Option<&Choice>) {
        let Some(new) = &mut self.review.new_ticket else {
            return;
        };
        let by = field.unwrap_or("assignee").to_owned();
        if chosen.id.is_empty() {
            new.names.remove(&by);
        } else {
            // The row of oneself says more than the name.
            let name = me.filter(|me| me.id == chosen.id).unwrap_or(chosen);
            new.names.insert(by, name.name.clone());
        }
        let id = Some(chosen.id.clone()).filter(|id| !id.is_empty());
        match field {
            None => new.draft.assignee = id,
            Some(field) => {
                let id = id.unwrap_or_default();
                new.draft.extras.insert(field.to_owned(), id);
            }
        }
    }

    /// Status, priority, assignee, project and labels, where the tracker has them.
    fn attributes(new: &NewTicket, options: &Options, cx: &Context<Self>) -> Div {
        let draft = &new.draft;
        let row = div().flex().flex_wrap().gap_3();
        let assignee = (options.assignable && new.tracker == Tracker::Linear).then(|| {
            Self::optional(
                "new-ticket-assignee",
                tr("Assignee"),
                &options.people,
                draft.assignee.as_deref(),
                tr("Unassigned"),
                Pick::Assignee,
                cx,
            )
        });
        if new.tracker == Tracker::Jira {
            return row;
        }
        let priorities = (0..)
            .zip(PRIORITIES)
            .map(|(at, name)| {
                (
                    tr(name).to_owned(),
                    at == draft.priority,
                    Pick::Priority(at),
                )
            })
            .collect();
        let priority = tr(PRIORITIES
            .get(usize::from(draft.priority))
            .copied()
            .unwrap_or_default());
        let labels = options
            .labels
            .iter()
            .map(|label| {
                let on = draft.labels.contains(&label.id);
                (label.name.clone(), on, Pick::Label(label.id.clone()))
            })
            .collect();
        let on: Vec<&str> = options
            .labels
            .iter()
            .filter(|label| draft.labels.contains(&label.id))
            .map(|label| label.name.as_str())
            .collect();
        let on = if on.is_empty() {
            tr("Labels").to_owned()
        } else {
            on.join(", ")
        };
        row.child(Self::optional(
            "new-ticket-status",
            tr("Status"),
            &options.states,
            draft.state.as_deref(),
            tr("Status"),
            Pick::State,
            cx,
        ))
        .child(Self::chooser(
            "new-ticket-priority",
            tr("Priority"),
            priority.to_owned(),
            priorities,
            Self::pick,
            cx,
        ))
        .children(assignee)
        .child(Self::optional(
            "new-ticket-project",
            tr("Project"),
            &options.projects,
            draft.project.as_deref(),
            tr("No Project"),
            Pick::Project,
            cx,
        ))
        .child(Self::chooser(
            "new-ticket-labels",
            tr("Labels"),
            on,
            labels,
            Self::pick,
            cx,
        ))
    }

    /// A required field of Jira: a choice where it has values, else a line to write in.
    fn extra_field(&self, index: usize, extra: &Extra, draft: &Draft, cx: &Context<Self>) -> Div {
        if extra.allowed.is_empty() {
            let field = Field::NewTicketExtra(extra.key.clone());
            return div()
                .flex()
                .flex_col()
                .gap_1()
                .child(extra.name.clone())
                .children(self.review.lines.get(&field).map(Input::new));
        }
        let now = draft.extras.get(&extra.key).cloned().unwrap_or_default();
        let many = extra.takes_many();
        let on = |id: &str| {
            if many {
                now.split(',').any(|part| part == id)
            } else {
                now == id
            }
        };
        let choices = extra
            .allowed
            .iter()
            .map(|one| {
                let then = if many {
                    toggled(&now, &one.id)
                } else {
                    one.id.clone()
                };
                let pick = Pick::Extra(extra.key.clone(), then);
                (one.name.clone(), on(&one.id), pick)
            })
            .collect();
        let shown: Vec<&str> = extra
            .allowed
            .iter()
            .filter(|one| on(&one.id))
            .map(|one| one.name.as_str())
            .collect();
        let shown = if shown.is_empty() {
            trf("Select {}", &[&extra.name])
        } else {
            shown.join(", ")
        };
        let id = format!("new-ticket-extra-{index}");
        Self::chooser(id, &extra.name, shown, choices, Self::pick, cx)
    }

    pub(super) fn new_ticket_view(&self, new: &NewTicket, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let heading = match new.tracker {
            Tracker::Linear => tr("New Linear issue"),
            Tracker::Jira => tr("New Jira issue"),
        };
        let title = Field::NewTicketTitle(new.tracker.name());
        let body = Field::NewTicketBody(new.tracker.name());
        let page = div()
            .id("new-ticket")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(button("new-ticket-back", tr("Back"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_new_ticket(window, cx)),
                    ))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(heading)),
            )
            .children(new.problem.clone());
        let options = new.options.as_ref();
        page.children(options.map(|options| Self::placed(new.tracker, options, cx)))
            .child(div().text_color(muted).child(tr("Title")))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .children(self.review.lines.get(&title).map(Input::new)),
                    )
                    .children((new.tracker == Tracker::Jira).then(|| Self::title_button(new, cx))),
            )
            .children(new.untitled.clone())
            .child(div().text_color(muted).child(tr("Description (optional)")))
            .children(self.review.texts.get(&body).map(Textarea::new))
            .children(options.map(|options| Self::attributes(new, options, cx)))
            .children(
                options
                    .filter(|options| options.assignable && new.tracker == Tracker::Jira)
                    .map(|options| self.person(new, options, None, tr("Assignee"), cx)),
            )
            .children(options.into_iter().flat_map(|options| {
                let extras = options.extras.iter().enumerate();
                extras.map(|(index, extra)| {
                    if extra.takes_person() {
                        self.person(new, options, Some(&extra.key), &extra.name, cx)
                    } else {
                        self.extra_field(index, extra, &new.draft, cx)
                    }
                })
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_color(muted)
                            .child(trf("{} to submit.", &["Ctrl+Enter"])),
                    )
                    .child(
                        button("new-ticket-create", tr("Create issue"), true, cx).on_click(
                            cx.listener(|this, _, window, cx| this.create_ticket(window, cx)),
                        ),
                    ),
            )
            .into_any_element()
    }
}
