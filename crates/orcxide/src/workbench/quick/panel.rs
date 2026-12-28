//! The menu of the quick commands: a search over them, which of them the keys would run, and adding one.
//!
//! Ported from Orca: `src/renderer/src/components/tab-bar/quick-commands/TabBarQuickCommandsMenuContent.tsx` and
//! `TabBarQuickCommandsList.tsx`, at commit ac959917b. Copyright (c) 2026 Lovecast Inc. See `licenses/orca-MIT.txt`.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{QuickCommand, search_quick_commands};

use super::Workbench;
use crate::i18n::tr;

pub(in crate::workbench) struct QuickPanel {
    /// Those of the project before those of every project.
    commands: Vec<QuickCommand>,
    /// The field of the search, when there is more than one command.
    query: Option<Entity<InputState>>,
    /// Which of those that are found the keys would run.
    at: usize,
    focus: FocusHandle,
    workbench: WeakEntity<Workbench>,
    _events: Option<Subscription>,
}

impl EventEmitter<DismissEvent> for QuickPanel {}

impl Focusable for QuickPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query
            .as_ref()
            .map_or_else(|| self.focus.clone(), |query| query.focus_handle(cx))
    }
}

impl QuickPanel {
    pub(super) fn new(
        mut commands: Vec<QuickCommand>,
        workbench: WeakEntity<Workbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        commands.sort_by_key(|command| command.repository.is_none());
        let query = (commands.len() > 1).then(|| {
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search quick commands...")))
        });
        let events = query.as_ref().map(|query| {
            cx.subscribe_in(query, window, |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.at = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.run(this.at, window, cx),
                _ => {}
            })
        });
        Self {
            commands,
            query,
            at: 0,
            focus: cx.focus_handle(),
            workbench,
            _events: events,
        }
    }

    fn found(&self, cx: &App) -> Vec<usize> {
        let query = self
            .query
            .as_ref()
            .map_or_else(String::new, |query| query.read(cx).value().to_string());
        search_quick_commands(&self.commands, &query)
    }

    /// Run the command that is `at` among those found.
    fn run(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self
            .found(cx)
            .get(at)
            .map(|&found| self.commands[found].clone())
        else {
            return;
        };
        cx.emit(DismissEvent);
        let _ = self.workbench.update(cx, |this, cx| {
            this.run_quick_command(&command, window, cx);
        });
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.found(cx).len().max(1);
        match event.keystroke.key.as_str() {
            "down" => self.at = (self.at + 1) % count,
            "up" => self.at = (self.at + count - 1) % count,
            "escape" => cx.emit(DismissEvent),
            // Where there is a field, it says when Enter is pressed.
            "enter" if self.query.is_none() => self.run(self.at, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for QuickPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, lit, border) = (theme.muted_foreground, theme.muted, theme.border);
        let found = self.found(cx);
        let rows = found.iter().enumerate().map(|(at, &index)| {
            let command = &self.commands[index];
            // A line is drawn between those of the project and the others.
            let first_global = command.repository.is_none()
                && at > 0
                && self.commands[found[at - 1]].repository.is_some();
            let label = command.label.clone();
            div()
                .id(("quick-run", index))
                .debug_selector(move || format!("quick-run-{index}"))
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(first_global, |row| row.border_t_1().border_color(border))
                .when(at == self.at, |row| row.bg(lit))
                .child(div().truncate().child(label))
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(command.body().lines().next().unwrap_or_default().to_owned()),
                )
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.at != at {
                        this.at = at;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.run(at, window, cx)))
        });
        let none = found.is_empty().then(|| {
            let said = if self.commands.is_empty() {
                tr("No commands")
            } else {
                tr("No commands match this search.")
            };
            div().px_2().py_1().text_color(muted).child(said)
        });
        let add = div()
            .id("quick-menu-add")
            .debug_selector(|| "quick-menu-add".to_owned())
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .border_t_1()
            .border_color(border)
            .hover(|row| row.bg(lit))
            .child(tr("Add command…"))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.emit(DismissEvent);
                let _ = this.workbench.update(cx, |this, cx| {
                    this.open_quick_form(None, window, cx);
                });
            }));
        div()
            .debug_selector(|| "quick-panel".to_owned())
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .w(px(320.))
            .p_1()
            .text_sm()
            .children(self.query.as_ref().map(Input::new))
            .child(
                div()
                    .id("quick-rows")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(rows)
                    .children(none),
            )
            .child(add)
    }
}
