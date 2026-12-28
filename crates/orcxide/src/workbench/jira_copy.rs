//! What a row of Jira copies: its key, its address, a prompt, and a prompt made from a template.
//!
//! The menu, the templates and the words follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/jira/listing/JiraIssueRowCopyMenu.tsx` and
//! `src/renderer/src/components/task-page/jira/creation/JiraPromptTemplatePopover.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::write::Field;
use crate::github::ticket_text::{self, JIRA_CUSTOM_TEMPLATE, JIRA_TEMPLATES};
use crate::github::tickets::{self, Detail};
use crate::github::trackers::{Ticket, Tracker};
use crate::i18n::tr;

/// The prompt that is being made from a template.
pub(super) struct PromptForm {
    key: String,
    title: String,
    /// What Jira says of the issue, once it answered.
    detail: Option<Detail>,
    problem: Option<SharedString>,
    /// The template by its id; `custom` is the one kept on this device.
    chosen: &'static str,
    ticket: u64,
}

/// What a row copies.
#[derive(Debug, Clone, Copy)]
enum Copy {
    Key,
    Url,
    Prompt,
    Template,
}

const CUSTOM: &str = "custom";

fn template_name(id: &str) -> &'static str {
    JIRA_TEMPLATES
        .iter()
        .find(|one| one.id == id)
        .map_or_else(|| tr("Custom template"), |one| tr(one.label))
}

impl Workbench {
    /// The button of a row of Jira whose menu copies it.
    pub(super) fn jira_copy_menu(
        index: usize,
        ticket: &Ticket,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let ticket = ticket.clone();
        Button::new(("ticket-copy", index))
            .debug_selector(move || format!("ticket-copy-{index}"))
            .label(tr("Copy"))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let item = |label: &'static str, what: Copy| {
                    let (workbench, ticket) = (workbench.clone(), ticket.clone());
                    PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.copy_of_row(&ticket, what, window, cx);
                        });
                    })
                };
                menu.item(item("Copy key", Copy::Key))
                    .item(item("Copy URL", Copy::Url))
                    .item(item("Copy prompt", Copy::Prompt))
                    .separator()
                    .item(item("Copy prompt from template", Copy::Template))
            })
    }

    fn copy_of_row(
        &mut self,
        ticket: &Ticket,
        what: Copy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match what {
            Copy::Key => self.copy_and_say(ticket.key.clone(), "Key copied", cx),
            Copy::Url => self.copy_and_say(ticket.url.clone(), "URL copied", cx),
            Copy::Prompt => self.copy_prompt_of(ticket.key.clone(), window, cx),
            Copy::Template => self.prompt_from_template(ticket, window, cx),
        }
    }

    fn copy_and_say(&mut self, text: String, said: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.tell(tr(said), cx);
    }

    /// The list has no descriptions: the issue is read for its prompt.
    fn copy_prompt_of(&mut self, key: String, window: &Window, cx: &mut Context<Self>) {
        let env = self.tracker_variables();
        self.tell(tr("Asking…"), cx);
        let reading = cx.background_spawn(async move { tickets::read(Tracker::Jira, &key, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(detail) => {
                    let prompt = ticket_text::jira_prompt(&detail);
                    this.copy_and_say(prompt, "Prompt copied", cx);
                }
                Err(error) => this.tell(error, cx),
            });
        })
        .detach();
    }

    pub(super) fn prompt_from_template(
        &mut self,
        ticket: &Ticket,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = self.review.jira_template.clone();
        let own = Field::JiraTemplate;
        self.review.texts.entry(own).or_insert_with(|| {
            let input = cx.new(|cx| {
                let mut input = TextareaState::new(window, cx).auto_grow(4, 12);
                input.set_value(
                    kept.unwrap_or_else(|| JIRA_CUSTOM_TEMPLATE.to_owned()),
                    window,
                    cx,
                );
                input
            });
            cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let written = input.read(cx).value().to_string();
                    this.keep_jira_template(written, cx);
                }
                cx.notify();
            })
            .detach();
            input
        });
        let other = self.text_field(Field::JiraTemplateOther, window, cx);
        other.update(cx, |input, cx| input.set_value("", window, cx));
        cx.observe(&other, |_, _, cx| cx.notify()).detach();
        let number = self.next_id();
        self.review.said = None;
        self.review.prompt_form = Some(PromptForm {
            key: ticket.key.clone(),
            title: ticket.title.clone(),
            detail: None,
            problem: Some(tr("Asking…").into()),
            chosen: JIRA_TEMPLATES[0].id,
            ticket: number,
        });
        let env = self.tracker_variables();
        let key = ticket.key.clone();
        let reading = cx.background_spawn(async move { tickets::read(Tracker::Jira, &key, &env) });
        cx.spawn_in(window, async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                let form = this.review.prompt_form.as_mut();
                let Some(form) = form.filter(|form| form.ticket == number) else {
                    return;
                };
                match read {
                    Ok(detail) => (form.detail, form.problem) = (Some(detail), None),
                    Err(error) => form.problem = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The prompt as it would be copied; none while the issue is read.
    pub(super) fn prompt_of_form(&self, cx: &App) -> Option<String> {
        let form = self.review.prompt_form.as_ref()?;
        let detail = form.detail.as_ref()?;
        let template = JIRA_TEMPLATES
            .iter()
            .find(|one| one.id == form.chosen)
            .map_or_else(
                || self.written(&Field::JiraTemplate, cx),
                |one| one.text.to_owned(),
            );
        let other = self.written(&Field::JiraTemplateOther, cx);
        let prompt = ticket_text::jira_from_template(&template, detail, &other);
        (!prompt.is_empty()).then_some(prompt)
    }

    fn copy_made_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt_of_form(cx) else {
            return;
        };
        self.close_prompt_form(window, cx);
        self.copy_and_say(prompt, "Prompt copied", cx);
    }

    fn close_prompt_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review.prompt_form = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn prompt_form_view(&self, form: &PromptForm, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let text = |field: Field| self.review.texts.get(&field).map(Textarea::new);
        let workbench = cx.weak_entity();
        let chosen = form.chosen;
        let chooser = Button::new("prompt-template")
            .debug_selector(|| "prompt-template".to_owned())
            .label(template_name(chosen))
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let ids = JIRA_TEMPLATES.iter().map(|one| one.id).chain([CUSTOM]);
                ids.fold(menu, |menu, id| {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(template_name(id)).checked(id == chosen);
                    menu.item(item.on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            if let Some(form) = &mut this.review.prompt_form {
                                form.chosen = id;
                                cx.notify();
                            }
                        });
                    }))
                })
            });
        let custom = (form.chosen == CUSTOM).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(tr("Template text"))
                .child(div().text_color(muted).child(tr(
                    "Use $jira-issue for the issue context and $other-prompt for your additional instructions. Saved on this device.",
                )))
                .children(text(Field::JiraTemplate))
        });
        let prompt = self.prompt_of_form(cx);
        div()
            .id("prompt-form")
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Copy prompt from template")),
            )
            .child(
                div()
                    .text_color(muted)
                    .child(format!("{} · {}", form.key, form.title)),
            )
            .children(form.problem.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tr("Template"))
                    .child(chooser),
            )
            .children(custom)
            .child(tr("Additional instructions (optional)"))
            .children(text(Field::JiraTemplateOther))
            .child(tr("Preview"))
            .child(
                div()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .p_2()
                    .flex_none()
                    .children(prompt),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("prompt-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_prompt_form(window, cx)),
                    ))
                    .child(
                        button("prompt-copy", tr("Copy prompt"), true, cx)
                            .debug_selector(|| "prompt-copy".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.copy_made_prompt(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
