//! Adding items to a project and giving an issue its type, from the Projects view. Both write on GitHub, so both are
//! asked about first.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::Editing;
use crate::github::projects::{self, Field, ISSUE_TYPE};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

impl Workbench {
    /// Show the field for what is to be added, or put it away.
    pub(super) fn toggle_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.projects.open else {
            return;
        };
        if open.adding.take().is_some() {
            cx.notify();
            return;
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr(
                "URL of an issue or pull request, or the title of a draft",
            ))
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.ask_add(window, cx);
            }
        });
        if let Some(open) = &mut self.projects.open {
            open.adding = Some((input, events));
        }
        cx.notify();
    }

    fn ask_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.projects.open else {
            return;
        };
        let Some((input, _)) = &open.adding else {
            return;
        };
        let what = input.read(cx).value().trim().to_owned();
        if what.is_empty() {
            return;
        }
        let project = open.project.id.clone();
        let draft = !what.starts_with("https://");
        let title = if draft {
            tr("Add a draft to the project?")
        } else {
            tr("Add this to the project?")
        };
        let lines = vec![
            Line::Text(open.project.title.clone()),
            Line::Item(what.clone()),
        ];
        let add = Choice::new("send", "Add", false, move |this, window, cx| {
            let (project, what) = (project.clone(), what.clone());
            this.ask_projects(
                move |gh| projects::add(gh, &project, &what),
                |this, (), window, cx| {
                    if let Some(open) = &mut this.projects.open {
                        open.adding = None;
                    }
                    this.read_rows(window, cx);
                },
                window,
                cx,
            );
        });
        let ticket = self.next_id();
        let mut confirmation = Confirmation::new(title.to_owned(), lines, vec![add], ticket, cx);
        if let Some(focus) = window.focused(cx) {
            confirmation = confirmation.back_to(focus);
        }
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The field for what is added, while it is shown.
    pub(super) fn adding_row(&self, cx: &Context<Self>) -> Option<Div> {
        let (input, _) = self.projects.open.as_ref()?.adding.as_ref()?;
        Some(
            div()
                .flex()
                .flex_none()
                .gap_2()
                .child(div().flex_1().child(Input::new(input)))
                .child(
                    button("project-add-send", tr("Add"), true, cx)
                        .debug_selector(|| "project-add-send".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.ask_add(window, cx))),
                ),
        )
    }

    /// Ask GitHub which types the issues of the repository of `item` can have, and offer them.
    pub(super) fn offer_types(
        &mut self,
        item: String,
        field: Field,
        repository: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_projects(
            move |gh| projects::issue_types(gh, &repository),
            move |this, choices, _, cx| {
                if choices.is_empty() {
                    this.projects.said = Some(tr("This repository has no issue types").into());
                } else if let Some(open) = &mut this.projects.open {
                    let field = Field { choices, ..field };
                    open.editing = Some(Editing {
                        item,
                        field,
                        input: None,
                    });
                }
                cx.notify();
            },
            window,
            cx,
        );
    }

    /// Ask before an issue is given another type, or none.
    pub(super) fn ask_type(
        &mut self,
        editing: &Editing,
        new: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &self.projects.open else {
            return;
        };
        let Some(row) = open.rows.iter().find(|row| row.id == editing.item) else {
            return;
        };
        debug_assert_eq!(editing.field.data_type, ISSUE_TYPE);
        let now = row
            .cell(&editing.field)
            .map_or_default(|cell| cell.text.clone());
        let chosen = editing
            .field
            .choices
            .iter()
            .find(|(id, _)| *id == new)
            .map_or_default(|(_, name)| name.clone());
        let issue = row.content.clone();
        let mut lines = vec![Line::Text(row.title.clone())];
        if !now.is_empty() {
            lines.push(Line::Warning(trf("The type {} is replaced.", &[&now])));
        }
        if !chosen.is_empty() {
            lines.push(Line::Item(chosen));
        }
        let change = Choice::new(
            "send",
            "Change",
            !now.is_empty(),
            move |this, window, cx| {
                let (issue, new) = (issue.clone(), new.clone());
                this.ask_projects(
                    move |gh| projects::set_type(gh, &issue, &new),
                    |this, (), window, cx| this.read_rows(window, cx),
                    window,
                    cx,
                );
            },
        );
        let ticket = self.next_id();
        let title = tr("Change this on GitHub?").to_owned();
        let mut confirmation = Confirmation::new(title, lines, vec![change], ticket, cx);
        if let Some(focus) = window.focused(cx) {
            confirmation = confirmation.back_to(focus);
        }
        self.ask_confirmation(confirmation, window, cx);
    }
}
