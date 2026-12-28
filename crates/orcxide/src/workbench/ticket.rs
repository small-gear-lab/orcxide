//! One issue of Linear or Jira in place of the list: its title, its properties, its text and its comments.
//!
//! The layout and the words follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/issue-workspace/` and
//! `src/renderer/src/components/task-page/jira/issue-workspace/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::review::{day, untrusted};
use super::write::Field;
use crate::github::tickets::{self, Choice, Detail, Edit, Remark};
use crate::github::trackers::{Ticket, Tracker};
use crate::i18n::{tr, trf};

/// The issue that is shown.
pub(super) struct Shown {
    pub(super) tracker: Tracker,
    pub(super) key: String,
    pub(super) detail: Option<Detail>,
    pub(super) problem: Option<SharedString>,
    /// A change is on its way.
    sending: bool,
    /// Tells the last question about it from those before.
    ticket: u64,
}

const fn called(tracker: Tracker) -> &'static str {
    match tracker {
        Tracker::Linear => "Linear",
        Tracker::Jira => "Jira",
    }
}

/// The labels of a line in which commas part them.
fn labels_of(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Workbench {
    /// Show an issue of a tracker in place of the list.
    pub(super) fn open_ticket(
        &mut self,
        tracker: Tracker,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ticket_fields(&key, window, cx);
        self.review.said = None;
        self.review.form = None;
        self.review.open = None;
        self.review.ticket = Some(Shown {
            tracker,
            key,
            detail: None,
            problem: None,
            sending: false,
            ticket: 0,
        });
        self.read_ticket(window, cx);
    }

    /// The fields of the page of `key`; what was typed in them stays.
    fn ticket_fields(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        for field in [
            Field::TicketTitle(key.to_owned()),
            Field::TicketLabels(key.to_owned()),
        ] {
            if self.review.lines.contains_key(&field) {
                continue;
            }
            let input = cx.new(|cx| InputState::new(window, cx));
            let title = matches!(field, Field::TicketTitle(_));
            cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if title {
                        this.save_title(window, cx);
                    } else {
                        this.save_labels(window, cx);
                    }
                }
            })
            .detach();
            self.review.lines.insert(field, input);
        }
        let comment = Field::TicketComment(key.to_owned());
        self.review.texts.entry(comment).or_insert_with(|| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 8)
                    .placeholder(tr("Leave a comment..."))
            })
        });
    }

    /// Ask the tracker about the issue that is shown, again when it was asked before.
    pub(super) fn read_ticket(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let env = self.tracker_variables();
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        shown.ticket = ticket;
        shown.problem = Some(tr("Asking…").into());
        let (tracker, key) = (shown.tracker, shown.key.clone());
        cx.notify();
        let asking = cx.background_spawn(async move { tickets::read(tracker, &key, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let found = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.ticket_read(ticket, found, window, cx);
            });
        })
        .detach();
    }

    fn ticket_read(
        &mut self,
        ticket: u64,
        found: Result<Detail, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another issue may be shown by now.
        let Some(shown) = self.review.ticket.as_mut().filter(|s| s.ticket == ticket) else {
            return;
        };
        let detail = match found {
            Ok(detail) => detail,
            Err(error) => {
                shown.problem = Some(error.into());
                return cx.notify();
            }
        };
        let before = shown.detail.take();
        let filled = [
            (
                Field::TicketTitle(shown.key.clone()),
                before.as_ref().map(|d| d.title.clone()),
                detail.title.clone(),
            ),
            (
                Field::TicketLabels(shown.key.clone()),
                before.as_ref().map(|d| d.labels.join(", ")),
                detail.labels.join(", "),
            ),
        ];
        shown.detail = Some(detail);
        shown.problem = None;
        for (field, before, now) in filled {
            if let Some(input) = self.review.lines.get(&field) {
                // What is being typed stays.
                let value = input.read(cx).value();
                if value.is_empty() || before.is_some_and(|before| value == before) {
                    input.update(cx, |input, cx| input.set_value(now, window, cx));
                }
            }
        }
        cx.notify();
    }

    /// Send a change of the issue that is shown, and read it again.
    pub(super) fn edit_ticket(&mut self, edit: Edit, window: &Window, cx: &mut Context<Self>) {
        let env = self.tracker_variables();
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        let Some(detail) = &shown.detail else {
            return;
        };
        if shown.sending {
            self.review.said = Some(tr("Wait for what is being sent").into());
            return cx.notify();
        }
        shown.sending = true;
        let (tracker, key, id) = (shown.tracker, shown.key.clone(), detail.id.clone());
        self.review.said = None;
        cx.notify();
        let sent = edit.clone();
        let to = key.clone();
        let sending =
            cx.background_spawn(async move { tickets::edit(tracker, &to, &id, &sent, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let done = sending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let shown = this.review.ticket.as_mut().filter(|s| s.key == key);
                if let Some(shown) = shown {
                    shown.sending = false;
                }
                match done {
                    Ok(()) => {
                        this.ticket_changed(&key, &edit, window, cx);
                        this.read_ticket(window, cx);
                    }
                    Err(error) => {
                        this.review.said = Some(trf("Not done: {}", &[&error]).into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Forget a comment that was sent, and ask the list how things are now.
    fn ticket_changed(
        &mut self,
        key: &str,
        edit: &Edit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Edit::Comment(sent) = edit
            && let Some(input) = self.review.texts.get(&Field::TicketComment(key.to_owned()))
            // What was typed since then stays.
            && input.read(cx).value() == sent.as_str()
        {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.ask_trackers(window, cx);
    }

    fn typed_line(&self, field: &Field, cx: &App) -> String {
        let input = self.review.lines.get(field);
        input.map_or_else(String::new, |input| input.read(cx).value().to_string())
    }

    fn save_title(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let typed = self.typed_line(&Field::TicketTitle(shown.key.clone()), cx);
        let typed = typed.trim().to_owned();
        let changed = shown.detail.as_ref().is_some_and(|d| d.title != typed);
        if changed && !typed.is_empty() {
            self.edit_ticket(Edit::Title(typed), window, cx);
        }
    }

    fn save_labels(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let labels = labels_of(&self.typed_line(&Field::TicketLabels(shown.key.clone()), cx));
        if shown.detail.as_ref().is_some_and(|d| d.labels != labels) {
            self.edit_ticket(Edit::Labels(labels), window, cx);
        }
    }

    pub(super) fn send_ticket_comment(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let field = Field::TicketComment(shown.key.clone());
        let body = self.review.texts.get(&field).map(|i| i.read(cx).value());
        let body = body.map_or_default(|body| body.to_string());
        if body.trim().is_empty() {
            self.review.said = Some(tr("Write a comment first").into());
            return cx.notify();
        }
        self.edit_ticket(Edit::Comment(body), window, cx);
    }

    /// A property as a button whose menu has the other values.
    fn property(
        id: &'static str,
        name: &'static str,
        now: &str,
        choices: Vec<(String, bool, Edit)>,
        cx: &Context<Self>,
    ) -> Div {
        let workbench = cx.weak_entity();
        let chooser = Button::new(id)
            .debug_selector(move || id.to_owned())
            .label(now.to_owned())
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                choices.iter().fold(menu, |menu, (label, checked, edit)| {
                    let (workbench, edit) = (workbench.clone(), edit.clone());
                    let item = PopupMenuItem::new(label.clone()).checked(*checked);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.edit_ticket(edit.clone(), window, cx);
                        });
                    }))
                })
            });
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().text_color(cx.theme().muted_foreground).child(name))
            .child(chooser)
    }

    fn properties(detail: &Detail, cx: &Context<Self>) -> Div {
        let options = |all: &[Choice], now: &str, to: &dyn Fn(&Choice) -> Edit| {
            all.iter()
                .map(|one| (one.name.clone(), one.name == now, to(one)))
                .collect::<Vec<_>>()
        };
        let states = options(&detail.states, &detail.state, &|state| {
            Edit::State(state.name.clone())
        });
        let mut priorities = options(&detail.priorities, &detail.priority, &|priority| {
            Edit::Priority(Some(priority.id.clone()))
        });
        let mut people = options(&detail.people, &detail.assignee, &|person| {
            Edit::Assignee(Some(person.id.clone()))
        });
        people.insert(
            0,
            (
                tr("Unassigned").to_owned(),
                detail.assignee.is_empty(),
                Edit::Assignee(None),
            ),
        );
        // Linear has "no priority" among its own.
        if detail.tracker == Tracker::Jira {
            priorities.insert(
                0,
                (
                    tr("No priority").to_owned(),
                    detail.priority.is_empty(),
                    Edit::Priority(None),
                ),
            );
        }
        let or = |value: &str, absent: &'static str| {
            if value.is_empty() {
                tr(absent).to_owned()
            } else {
                value.to_owned()
            }
        };
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap_3()
            .items_center()
            .child(Self::property(
                "ticket-status",
                tr("Status"),
                &or(&detail.state, "Status"),
                states,
                cx,
            ))
            .child(Self::property(
                "ticket-priority",
                tr("Priority"),
                &or(&detail.priority, "No priority"),
                priorities,
                cx,
            ))
            .child(Self::property(
                "ticket-assignee",
                tr("Assignee"),
                &or(&detail.assignee, "Unassigned"),
                people,
                cx,
            ))
            .children((!detail.project.is_empty()).then(|| {
                div().text_color(cx.theme().muted_foreground).child(format!(
                    "{} · {}",
                    tr("Project"),
                    detail.project
                ))
            }))
            .children((detail.tracker == Tracker::Linear).then(|| Self::team_labels(detail, cx)))
    }

    /// The labels of an issue of Linear, each of the team's to be put on or taken off.
    fn team_labels(detail: &Detail, cx: &Context<Self>) -> Div {
        let on: Vec<String> = detail
            .team_labels
            .iter()
            .filter(|label| detail.labels.contains(&label.name))
            .map(|label| label.id.clone())
            .collect();
        let choices = detail
            .team_labels
            .iter()
            .map(|label| {
                let checked = on.contains(&label.id);
                let mut then = on.clone();
                if checked {
                    then.retain(|id| *id != label.id);
                } else {
                    then.push(label.id.clone());
                }
                (label.name.clone(), checked, Edit::Labels(then))
            })
            .collect();
        let now = if detail.labels.is_empty() {
            tr("Labels").to_owned()
        } else {
            detail.labels.join(", ")
        };
        Self::property("ticket-labels", tr("Labels"), &now, choices, cx)
    }

    fn close_ticket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.ticket = None;
        self.review.said = None;
        self.focus_active(window, cx);
    }

    fn ticket_heading(shown: &Shown, cx: &Context<Self>) -> Div {
        let tracker = called(shown.tracker);
        let heading = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                button("ticket-back", tr("Back"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.close_ticket(window, cx))),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{tracker} · {}", shown.key)),
            )
            .child(div().flex_1())
            .child(
                button("ticket-reload", tr("Reload"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.read_ticket(window, cx))),
            );
        let Some(detail) = &shown.detail else {
            return heading;
        };
        let copy = |id: &'static str, label: &'static str, text: String| {
            button(id, label, false, cx).on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                this.review.said = Some(tr("Copied").into());
                cx.notify();
            }))
        };
        let url = detail.url.clone();
        let web = url.starts_with("https://") || url.starts_with("http://");
        let wanted = Ticket {
            tracker: shown.tracker,
            key: detail.key.clone(),
            title: detail.title.clone(),
            url: url.clone(),
            state: detail.state.clone(),
            category: String::new(),
            status: String::new(),
        };
        heading
            .child(copy("ticket-copy-url", tr("Copy URL"), url.clone()))
            .child(copy(
                "ticket-copy-key",
                tr("Copy identifier"),
                detail.key.clone(),
            ))
            .children(web.then(|| {
                button("ticket-browser", trf("Open on {}", &[tracker]), false, cx)
                    .on_click(move |_, _, cx| cx.open_url(&url))
            }))
            .child(
                button("ticket-workspace", tr("Start workspace"), true, cx).on_click(cx.listener(
                    move |this, _, window, cx| this.work_on_ticket(wanted.clone(), window, cx),
                )),
            )
    }

    fn remark(index: usize, remark: &Remark, markdown: bool, cx: &Context<Self>) -> Div {
        let author = if remark.author.is_empty() {
            tr("Unknown").to_owned()
        } else {
            remark.author.clone()
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{author} · {}", day(&remark.when))),
            )
            .child(Self::said(("ticket-remark", index), &remark.body, markdown))
    }

    /// Markdown as Linear has it; what is read of a Jira document is shown line by line.
    fn said(id: impl Into<ElementId>, text: &str, markdown: bool) -> Div {
        if markdown {
            return div().child(untrusted(id, text));
        }
        div().children(text.lines().map(|line| {
            div()
                .min_h(rems(1.2))
                .child(SharedString::from(line.to_owned()))
        }))
    }

    pub(super) fn ticket_view(&self, shown: &Shown, cx: &Context<Self>) -> AnyElement {
        let page = div()
            .id("ticket")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(Self::ticket_heading(shown, cx))
            .children(
                shown
                    .problem
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            )
            .children(
                self.review
                    .said
                    .clone()
                    .map(|said| div().flex_none().child(said)),
            );
        let Some(detail) = &shown.detail else {
            return page.into_any_element();
        };
        page.children(
            detail
                .problems
                .iter()
                .map(|problem| div().text_color(cx.theme().danger).child(problem.clone())),
        )
        .child(self.ticket_body(shown, detail, cx))
        .into_any_element()
    }

    fn ticket_body(&self, shown: &Shown, detail: &Detail, cx: &Context<Self>) -> Stateful<Div> {
        let markdown = detail.tracker == Tracker::Linear;
        let line = |field: Field| self.review.lines.get(&field).map(Input::new);
        let muted = cx.theme().muted_foreground;
        let description = if detail.description.trim().is_empty() {
            div()
                .text_color(muted)
                .child(tr("No description provided."))
        } else {
            Self::said("ticket-description", &detail.description, markdown)
        };
        let comments = detail
            .comments
            .iter()
            .enumerate()
            .map(|(index, remark)| Self::remark(index, remark, markdown, cx));
        let labels = (detail.tracker == Tracker::Jira).then(|| {
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .child(div().text_color(muted).child(tr("Labels")))
                .children(line(Field::TicketLabels(shown.key.clone())))
        });
        let comment = Field::TicketComment(shown.key.clone());
        div()
            .id("ticket-body")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(muted).child(tr("Title")))
                    .children(line(Field::TicketTitle(shown.key.clone()))),
            )
            .child(Self::properties(detail, cx))
            .children(labels)
            .child(div().flex_none().child(description))
            .child(div().flex_none().text_color(muted).child(tr("Comments")))
            .when(detail.comments.is_empty(), |body| {
                body.child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(tr("No comments yet.")),
                )
            })
            .children(comments)
            .children(self.review.texts.get(&comment).map(Textarea::new))
            .child(div().flex().flex_none().justify_end().child(
                button("ticket-comment", tr("Comment"), true, cx).on_click(
                    cx.listener(|this, _, window, cx| this.send_ticket_comment(window, cx)),
                ),
            ))
    }
}
