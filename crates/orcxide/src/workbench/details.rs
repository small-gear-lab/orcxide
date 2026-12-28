//! The form for what the user says about a workspace.

use crate::i18n::{tr, trf};
use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::{Details, Link, RepositoryConfig, Step};

use super::Workbench;
use super::emoji_field::EmojiField;
use super::linked_work::{Linked, merged};
use crate::backend::Change;

pub(super) use super::listing::name_of;

pub(super) struct Form {
    path: PathBuf,
    pub(super) details: Details,
    /// The links as the form was opened, so that those made meanwhile stay.
    links: Vec<Link>,
    /// The primary checkout of the repository; none for a folder.
    pub(super) primary: Option<PathBuf>,
    pub(super) linked: Linked,
    /// The primary checkout, and the steps that its `orca.yaml` has scripts for.
    steps: Vec<(PathBuf, Step)>,
    name: Entity<InputState>,
    comment: Entity<InputState>,
    _events: [Subscription; 2],
}

impl Workbench {
    pub(super) fn edit_details(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let details = self
            .sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(&path))
            .cloned()
            .unwrap_or_default();
        let primary = self.sidebar.projects.iter().find_map(|project| {
            let linked = project.worktrees.iter().any(|w| w.path == path);
            linked.then(|| project.repository.path.clone())
        });
        let steps = primary.clone().map_or_else(Vec::new, |primary| {
            let config = RepositoryConfig::load(&primary).unwrap_or_default();
            [
                (Step::Suspend, config.suspend),
                (Step::Resume, config.resume),
            ]
            .into_iter()
            .filter_map(|(step, script)| script.map(|_| (primary.clone(), step)))
            .collect()
        });
        let mut field = |value: &Option<String>, placeholder: &'static str| {
            let value = value.clone().unwrap_or_default();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            });
            let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    && !this.take_emoji(input, None, window, cx)
                {
                    this.save_details(window, cx);
                }
            });
            (input, events)
        };
        let (name, named) = field(&details.name, tr("Name"));
        let (comment, commented) = field(&details.comment, tr("Comment"));
        Self::watch_emoji(&name, window, cx);
        name.update(cx, |input, cx| input.focus(window, cx));
        let linked = Self::linked_field(window, cx);
        self.form = Some(Form {
            path,
            links: details.links.clone(),
            primary,
            linked,
            details,
            steps,
            name,
            comment,
            _events: [named, commented],
        });
        cx.notify();
    }

    pub(super) fn save_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.take() else {
            return;
        };
        let text = |input: &Entity<InputState>| {
            let value = input.read(cx).value().trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        let now = self
            .sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(&form.path))
            .map_or_default(|details| details.links.clone());
        let details = Details {
            name: text(&form.name),
            comment: text(&form.comment),
            links: merged(&form.links, &form.details.links, &now),
            ..form.details
        };
        self.sidebar.emoji = EmojiField::default();
        self.focus_active(window, cx);
        let change = Change::Details {
            path: form.path,
            details,
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.sidebar.emoji = EmojiField::default();
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The status, the pin and the bell of the workspace.
    fn toggles(&self, form: &Form, cx: &Context<Self>) -> [Stateful<Div>; 3] {
        let button = |id: &'static str, label: String| super::dialog::button(id, label, false, cx);
        [
            button(
                "status",
                trf(
                    "Status: {}",
                    &[&self.prefs.board.name_of(form.details.status)],
                ),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.form {
                    let board = &this.prefs.board;
                    let now = board.column(form.details.status);
                    let at = board.statuses.iter().position(|s| s.id == now);
                    let next = at.map_or(0, |at| (at + 1) % board.statuses.len());
                    let next = board.statuses.get(next).map(|s| s.id);
                    form.details.status = next.unwrap_or_default();
                    cx.notify();
                }
            })),
            button(
                "pin",
                if form.details.pinned {
                    tr("Unpin").to_owned()
                } else {
                    tr("Pin").to_owned()
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.form {
                    form.details.pinned = !form.details.pinned;
                    cx.notify();
                }
            })),
            button(
                "mute",
                if form.details.muted {
                    tr("Unmute").to_owned()
                } else {
                    tr("Mute").to_owned()
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.form {
                    form.details.muted = !form.details.muted;
                    cx.notify();
                }
            })),
        ]
    }

    pub(super) fn form(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;
        let button = |id: &'static str, label: String| super::dialog::button(id, label, false, cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_form(window, cx);
                    }
                }))
                .child(self.emoji_input(&form.name, cx))
                .child(Input::new(&form.comment))
                .children(self.linked_view(cx))
                .children(form.steps.iter().map(|(primary, step)| {
                    let (primary, step, path) = (primary.clone(), *step, form.path.clone());
                    button(step.name(), super::sidebar::step_name(step).to_owned()).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.close_form(window, cx);
                            this.environment_step(primary.clone(), path.clone(), step, window, cx);
                        }),
                    )
                }))
                .children(self.toggles(form, cx))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            super::dialog::button("cancel-details", tr("Cancel"), false, cx)
                                .debug_selector(|| "cancel-details".to_owned())
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close_form(window, cx)),
                                ),
                        )
                        .child(
                            super::dialog::button("save", tr("Save"), true, cx)
                                .debug_selector(|| "save".to_owned())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.save_details(window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
