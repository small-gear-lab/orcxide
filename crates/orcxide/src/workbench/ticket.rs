//! One issue of Linear or Jira in place of the list: what is typed there, and what is sent.
//!
//! The behaviour and the words follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/issue-workspace/`,
//! `src/renderer/src/components/task-page/linear/item-drawer/` and
//! `src/renderer/src/components/task-page/jira/issue-workspace/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice as Answer, Confirmation, Line};
use super::write::Field;
use crate::github::tickets::{self, Detail, Done, Edit};
use crate::github::trackers::Tracker;
use crate::i18n::{tr, trf};

mod view;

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
    /// The description of Linear is being typed in.
    pub(super) describing: bool,
    /// What of the page is open to be filled in.
    open: Option<Panel>,
    /// What is wrong with the points that were typed.
    estimate_problem: Option<SharedString>,
}

/// A part of the page that is opened to fill it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Estimate,
    SubIssue,
}

/// The labels of a line in which commas part them.
fn labels_of(text: &str) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for label in text.split(',').map(str::trim) {
        if !label.is_empty() && !labels.iter().any(|known| known == label) {
            labels.push(label.to_owned());
        }
    }
    labels
}

/// What has to be put on and taken off to make `before` of a line into `after`.
fn label_changes(before: &[String], after: &[String]) -> Edit {
    let without = |of: &[String], these: &[String]| {
        of.iter()
            .filter(|label| !these.contains(label))
            .cloned()
            .collect()
    };
    Edit::Labels {
        add: without(after, before),
        remove: without(before, after),
    }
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
        self.review.finder = None;
        self.review.ticket = Some(Shown {
            tracker,
            key,
            detail: None,
            problem: None,
            sending: false,
            ticket: 0,
            describing: false,
            open: None,
            estimate_problem: None,
        });
        self.read_ticket(window, cx);
    }

    /// The fields of the page of `key`. What was typed and not sent stays; the rest is filled anew.
    fn ticket_fields(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        for field in [
            Field::TicketTitle(key.to_owned()),
            Field::TicketLabels(key.to_owned()),
            Field::TicketDescription(key.to_owned()),
        ] {
            let typed = self.typed_in(&field, cx);
            if self.review.filled.get(&field) == Some(&typed) {
                self.review.filled.remove(&field);
                self.review.lines.remove(&field);
                self.review.texts.remove(&field);
            }
        }
        for field in [
            Field::TicketTitle(key.to_owned()),
            Field::TicketLabels(key.to_owned()),
            Field::TicketEstimate(key.to_owned()),
            Field::TicketSubIssue(key.to_owned()),
        ] {
            if self.review.lines.contains_key(&field) {
                continue;
            }
            let placeholder = match field {
                Field::TicketLabels(_) => tr("backend, bug"),
                Field::TicketEstimate(_) => tr("Custom estimate"),
                Field::TicketSubIssue(_) => tr("Sub-issue title"),
                _ => "",
            };
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let of = field.clone();
            cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                let enter = matches!(event, InputEvent::PressEnter { .. });
                match of {
                    Field::TicketTitle(_) => {
                        // Linear keeps a title when the field is left, Jira when it is asked to.
                        let linear = (this.review.ticket.as_ref())
                            .is_some_and(|shown| shown.tracker == Tracker::Linear);
                        // A field of a page that is gone does not speak.
                        let current = this.review.lines.get(&of) == Some(input);
                        if current && (enter || linear && matches!(event, InputEvent::Blur)) {
                            this.save_title(window, cx);
                        }
                    }
                    Field::TicketLabels(_) if enter => this.save_labels(window, cx),
                    Field::TicketEstimate(_) if enter => this.save_estimate(window, cx),
                    Field::TicketSubIssue(_) if enter => this.create_sub_issue(window, cx),
                    _ => {}
                }
            })
            .detach();
            self.review.lines.insert(field, input);
        }
        let comment = Field::TicketComment(key.to_owned());
        self.review
            .texts
            .entry(comment)
            .or_insert_with(|| cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8)));
        let description = Field::TicketDescription(key.to_owned());
        self.review.texts.entry(description).or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(4, 24)
                    .placeholder(tr("No description provided."))
            });
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::Blur
                | InputEvent::PressEnter {
                    secondary: true, ..
                } => {
                    this.save_description(window, cx);
                }
                _ => {}
            })
            .detach();
            input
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
        let filled = [
            (Field::TicketTitle(shown.key.clone()), detail.title.clone()),
            (
                Field::TicketLabels(shown.key.clone()),
                detail.labels.join(", "),
            ),
        ];
        shown.detail = Some(detail);
        shown.problem = None;
        for (field, now) in filled {
            let value = self.typed_in(&field, cx);
            // What is being typed stays.
            if (value.is_empty() || self.review.filled.get(&field) == Some(&value))
                && let Some(input) = self.review.lines.get(&field)
            {
                input.update(cx, |input, cx| input.set_value(now.clone(), window, cx));
                self.review.filled.insert(field, now);
            }
        }
        cx.notify();
    }

    fn typed_in(&self, field: &Field, cx: &App) -> String {
        self.written(field, cx)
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
                    Ok(Done::Changed(theirs)) => {
                        if let Edit::Description { text, .. } = edit {
                            this.ask_write_over(key, text, theirs, window, cx);
                        }
                    }
                    Ok(done) => {
                        this.ticket_changed(&key, &edit, &done, window, cx);
                        if this.review.ticket.as_ref().is_some_and(|s| s.key == key) {
                            this.read_ticket(window, cx);
                        }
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

    /// Forget what was sent, say what came of it, and ask the list how things are now.
    fn ticket_changed(
        &mut self,
        key: &str,
        edit: &Edit,
        done: &Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match edit {
            Edit::Comment(sent) => {
                if let Some(input) = self.review.texts.get(&Field::TicketComment(key.to_owned()))
                    // What was typed since then stays.
                    && input.read(cx).value() == sent.as_str()
                {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
            }
            Edit::Title(title) => {
                let field = Field::TicketTitle(key.to_owned());
                self.review.filled.insert(field, title.clone());
            }
            Edit::Description { text, .. } => {
                let field = Field::TicketDescription(key.to_owned());
                self.review.filled.insert(field.clone(), text.clone());
                let typed = self.written(&field, cx);
                if let Some(shown) = self.review.ticket.as_mut().filter(|s| s.key == key)
                    && typed.trim_end() == text
                {
                    shown.describing = false;
                }
            }
            Edit::Project(_) => self.review.said = Some(tr("Project updated").into()),
            Edit::SubIssue { title, .. } => {
                let field = Field::TicketSubIssue(key.to_owned());
                if self.written(&field, cx).trim() == title
                    && let Some(input) = self.review.lines.get(&field)
                {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                }
                if let Some(shown) = self.review.ticket.as_mut().filter(|s| s.key == key) {
                    shown.open = None;
                }
            }
            _ => {}
        }
        if let Done::Created(made) = done {
            self.review.said = Some(trf("Created {}", &[made]).into());
        }
        self.ask_trackers(window, cx);
        cx.notify();
    }

    fn save_title(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let field = Field::TicketTitle(shown.key.clone());
        let written = self.written(&field, cx);
        let typed = written.trim().to_owned();
        let Some(detail) = &shown.detail else {
            return;
        };
        // A title with spaces around it is not written anew for that.
        if detail.title == typed || self.review.filled.get(&field) == Some(&written) {
            return;
        }
        if typed.is_empty() {
            self.review.said = Some(tr("Title is required").into());
            return cx.notify();
        }
        self.edit_ticket(Edit::Title(typed), window, cx);
    }

    /// Put the title back as it was.
    pub(super) fn drop_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let field = Field::TicketTitle(shown.key.clone());
        if let (Some(detail), Some(input)) = (&shown.detail, self.review.lines.get(&field)) {
            let title = detail.title.clone();
            input.update(cx, |input, cx| input.set_value(title.clone(), window, cx));
            self.review.filled.insert(field, title);
        }
    }

    fn save_labels(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let field = Field::TicketLabels(shown.key.clone());
        let written = self.written(&field, cx);
        // Against what the field was filled with: what others added since then stays.
        let before = labels_of(self.review.filled.get(&field).map_or("", String::as_str));
        let after = labels_of(&written);
        let edit = label_changes(&before, &after);
        if matches!(&edit, Edit::Labels { add, remove } if add.is_empty() && remove.is_empty()) {
            return;
        }
        self.review.filled.insert(field, written);
        self.edit_ticket(edit, window, cx);
    }

    /// Open the description to type in it.
    pub(super) fn describe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        let Some(detail) = &shown.detail else {
            return;
        };
        let field = Field::TicketDescription(shown.key.clone());
        let now = detail.description.clone();
        shown.describing = true;
        let typed = self.written(&field, cx);
        let Some(input) = self.review.texts.get(&field).cloned() else {
            return;
        };
        // A draft that was not sent stays.
        if typed.is_empty() || self.review.filled.get(&field) == Some(&typed) {
            input.update(cx, |input, cx| input.set_value(now.clone(), window, cx));
            self.review.filled.insert(field, now);
        }
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Give the typing up.
    pub(super) fn drop_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        shown.describing = false;
        let field = Field::TicketDescription(shown.key.clone());
        if let Some(input) = self.review.texts.get(&field) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.review.filled.remove(&field);
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn save_description(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A question about it is on the screen already.
        if self.confirmation.is_some() {
            return;
        }
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        if !shown.describing {
            return;
        }
        let field = Field::TicketDescription(shown.key.clone());
        let key = shown.key.clone();
        let text = self.written(&field, cx).trim_end().to_owned();
        let was = self.review.filled.get(&field).cloned().unwrap_or_default();
        if text == was.trim_end() {
            if let Some(shown) = &mut self.review.ticket {
                shown.describing = false;
            }
            return cx.notify();
        }
        if !text.trim().is_empty() {
            return self.edit_ticket(Edit::Description { text, was }, window, cx);
        }
        let mut lines = vec![Line::Warning(tr("This text is lost:").to_owned())];
        lines.extend(beginning(&was));
        let remove = Answer::new(
            "description-remove",
            "Remove",
            true,
            move |this, window, cx| {
                let edit = Edit::Description {
                    text: String::new(),
                    was: was.clone(),
                };
                this.edit_ticket(edit, window, cx);
            },
        );
        let title = trf("Remove the description of {}?", &[&key]);
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Someone changed the description while it was typed in: ask before theirs is written over.
    fn ask_write_over(
        &mut self,
        key: String,
        text: String,
        theirs: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = vec![Line::Warning(
            tr("It was changed in Linear while you wrote. This text of theirs is lost:").to_owned(),
        )];
        lines.extend(beginning(&theirs));
        let title = trf("Write over the description of {}?", &[&key]);
        let over = Answer::new(
            "description-over",
            "Write over it",
            true,
            move |this, window, cx| {
                // Only the issue that was asked about.
                if this.review.ticket.as_ref().is_some_and(|s| s.key == key) {
                    let edit = Edit::Description {
                        text: text.clone(),
                        was: theirs.clone(),
                    };
                    this.edit_ticket(edit, window, cx);
                }
            },
        );
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![over], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn save_estimate(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        let field = Field::TicketEstimate(shown.key.clone());
        let typed = self.written(&field, cx);
        let points = match typed.trim() {
            "" => None,
            typed => {
                let Ok(points) = typed.parse::<u32>() else {
                    if let Some(shown) = &mut self.review.ticket {
                        shown.estimate_problem =
                            Some(tr("Estimate must be a non-negative integer").into());
                    }
                    return cx.notify();
                };
                Some(points)
            }
        };
        self.set_estimate(points, window, cx);
    }

    fn set_estimate(&mut self, points: Option<u32>, window: &Window, cx: &mut Context<Self>) {
        if let Some(shown) = &mut self.review.ticket {
            shown.open = None;
            shown.estimate_problem = None;
        }
        self.edit_ticket(Edit::Estimate(points), window, cx);
    }

    fn choose_estimate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        shown.open = (shown.open != Some(Panel::Estimate)).then_some(Panel::Estimate);
        shown.estimate_problem = None;
        let field = Field::TicketEstimate(shown.key.clone());
        let points = shown.detail.as_ref().and_then(|d| d.estimate);
        if let Some(input) = self.review.lines.get(&field) {
            let now = points.map_or_default(|p| p.to_string());
            input.update(cx, |input, cx| {
                input.set_value(now, window, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn write_sub_issue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.review.ticket else {
            return;
        };
        shown.open = (shown.open != Some(Panel::SubIssue)).then_some(Panel::SubIssue);
        let field = Field::TicketSubIssue(shown.key.clone());
        if let Some(input) = self.review.lines.get(&field) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn create_sub_issue(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let Some(detail) = &shown.detail else {
            return;
        };
        let title = self.written(&Field::TicketSubIssue(shown.key.clone()), cx);
        let title = title.trim().to_owned();
        if title.is_empty() {
            self.review.said = Some(tr("Title is required").into());
            return cx.notify();
        }
        let edit = Edit::SubIssue {
            title,
            team: detail.team_id.clone(),
            project: Some(detail.project_id.clone()).filter(|id| !id.is_empty()),
        };
        self.edit_ticket(edit, window, cx);
    }

    pub(super) fn send_ticket_comment(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.review.ticket else {
            return;
        };
        let body = self.written(&Field::TicketComment(shown.key.clone()), cx);
        if body.trim().is_empty() {
            self.review.said = Some(tr("Write a comment first").into());
            return cx.notify();
        }
        self.edit_ticket(Edit::Comment(body), window, cx);
    }

    /// Leave the page. As in Orca, what was typed in the title and description of Linear is sent.
    pub(super) fn close_ticket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let linear = (self.review.ticket.as_ref()).is_some_and(|s| s.tracker == Tracker::Linear);
        if linear {
            let describing = self.review.ticket.as_ref().is_some_and(|s| s.describing);
            if describing {
                self.save_description(window, cx);
            } else {
                self.save_title(window, cx);
            }
            // It asks first; the page stays until that is answered.
            if self.confirmation.is_some() {
                return;
            }
        }
        self.review.ticket = None;
        self.review.finder = None;
        self.review.said = None;
        self.focus_active(window, cx);
    }
}

/// The first lines of a text that would be lost.
fn beginning(text: &str) -> Vec<Line> {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let mut shown: Vec<Line> = lines
        .iter()
        .take(5)
        .map(|line| Line::Item(line.chars().take(100).collect()))
        .collect();
    if lines.len() > 5 {
        shown.push(Line::Item(trf(
            "and {} more",
            &[&(lines.len() - 5).to_string()],
        )));
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::{Edit, label_changes, labels_of};

    #[test]
    fn only_what_was_typed_is_put_on_and_taken_off() {
        let before = labels_of("a, b");
        let after = labels_of("b, c, , c");
        assert_eq!(
            label_changes(&before, &after),
            Edit::Labels {
                add: vec!["c".to_owned()],
                remove: vec!["a".to_owned()]
            }
        );
    }
}
