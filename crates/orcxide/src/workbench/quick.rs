// The list of the settings, the dialog, the menus and their words follow Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/renderer/src/components/settings/quick-commands/QuickCommandsList.tsx
//   src/renderer/src/components/settings/quick-commands/QuickCommandsPane.tsx
//   src/renderer/src/components/terminal-quick-commands/TerminalQuickCommandDialog.tsx
//   src/renderer/src/components/tab-bar/quick-commands/TabBarQuickCommandsMenuContent.tsx
//   src/renderer/src/components/terminal-pane/quick-commands/TerminalQuickCommandsSubmenu.tsx
//   src/renderer/src/lib/terminal/quick-commands/run-quick-command-in-new-tab.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Quick commands in the window: their list in the settings, the dialog that writes one, the menu in the tab bar and
//! the one of a terminal.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{QuickAction, QuickCommand};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use self::panel::QuickPanel;
use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::settings::{managed, read_document, save_document, switch};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::reader::Reader;
use crate::terminal_view::{Extra, TerminalView};

/// The key of the list in the file.
pub(super) const KEY: &str = "quick_commands";

#[derive(Default)]
pub(super) struct Quick {
    /// The dialog that starts an agent with choices of its own.
    pub(super) picker: Option<super::launch_picker::Picker>,
    /// The menu of the commands, while it is open.
    pub(super) menu: Option<Menu>,
    pub(super) commands: Vec<QuickCommand>,
    pub(super) form: Option<Form>,
    said: Option<SharedString>,
    /// The projects, and with `None` the commands of every project, that the settings list; all without it, so that a
    /// project that is added is listed too.
    pub(super) scope: Option<Scopes>,
}

pub(super) type Scopes = BTreeSet<Option<PathBuf>>;

/// The selection after `key` was ticked or unticked, out of `all`. One stays ticked, and all of them are "all".
fn toggled(scope: Option<&Scopes>, all: &Scopes, key: Option<&PathBuf>) -> Option<Scopes> {
    let mut chosen = scope.unwrap_or(all).clone();
    let key = key.cloned();
    // Ticked again when it was not there, and when nothing would be left.
    if !chosen.remove(&key) || chosen.is_empty() {
        chosen.insert(key);
    }
    (chosen != *all).then_some(chosen)
}

/// Where a new command goes: into the one scope that is listed, or else to the project that is shown.
fn new_in(scope: Option<&Scopes>, shown: Option<PathBuf>) -> Option<PathBuf> {
    match scope {
        Some(chosen) if chosen.len() == 1 => chosen.iter().next().cloned().flatten(),
        _ => shown,
    }
}

/// The menu of the commands.
pub(super) struct Menu {
    pub(super) panel: Entity<QuickPanel>,
    /// The group under whose button it is; under the tab bar when a key opened it.
    pub(super) at: Option<Id>,
    _dismissed: Subscription,
}

/// The dialog, while it is open.
pub(super) struct Form {
    /// The command that is edited; a new one without it.
    edited: Option<QuickCommand>,
    /// What is chosen with the buttons; the texts are in the fields.
    pub(super) draft: QuickCommand,
    pub(super) label: Entity<InputState>,
    /// The command, or the prompt.
    pub(super) text: Entity<TextareaState>,
    _events: [Subscription; 2],
}

/// How long a new shell is waited for, as long as Orca waits.
const SHELL_WAIT: Duration = Duration::from_secs(15);
/// How often it is looked at.
const SHELL_LOOK: Duration = Duration::from_millis(50);
/// For how many looks a screen that says something stays as it is, of a shell that does not say it is ready.
const SHELL_SETTLED: u32 = 20;

/// Enter `text` into the shell of a new terminal once it takes it: when its line editor asks for marked pastes, or
/// else when what it drew stays. Text that is sent earlier is echoed ahead of the prompt, and can be taken by what the
/// start of the shell asks.
fn enter_when_shell_ready(
    view: WeakEntity<TerminalView>,
    text: String,
    agents: Reader,
    window: &Window,
    cx: &Context<Workbench>,
) {
    cx.spawn_in(window, async move |_, cx| {
        let (mut screen, mut still, mut waited) = (String::new(), 0, Duration::ZERO);
        loop {
            cx.background_executor().timer(SHELL_LOOK).await;
            waited += SHELL_LOOK;
            // The terminal was closed.
            let Ok((ready, now)) =
                view.read_with(cx, |view, _| (view.takes_paste(), view.retained_text()))
            else {
                return;
            };
            still = if !now.trim().is_empty() && now == screen {
                still + 1
            } else {
                0
            };
            screen = now;
            if ready || still >= SHELL_SETTLED || waited >= SHELL_WAIT {
                break;
            }
        }
        // An agent that was started there meanwhile is not given a line that was meant for the shell.
        let _ = view.update(cx, |view, _| {
            if !view.read_by(&agents) {
                view.send_bytes(text.into_bytes());
            }
        });
    })
    .detach();
}

/// Put `new` where `old` stands in the file, or at the end; without `new`, take `old` out. The rest of the file stays.
fn store(
    file: &Path,
    old: Option<&QuickCommand>,
    new: Option<&QuickCommand>,
) -> Result<(), String> {
    let mut document = read_document(file)?;
    // The place of the old one, as the file has it now.
    let at = match old {
        Some(old) => Some(
            Config::parse(&document.to_string())?
                .quick_commands
                .iter()
                .position(|one| one == old)
                .ok_or_else(|| tr("The file of the settings changed; try again").to_owned())?,
        ),
        None => None,
    };
    let list = list_of(&mut document)?;
    match (at, new) {
        (Some(at), Some(new)) => {
            if let Some(table) = list.get_mut(at) {
                // The comments above it stay.
                let decor = table.decor().clone();
                *table = table_of(new);
                *table.decor_mut() = decor;
            }
        }
        (Some(at), None) => {
            list.remove(at);
        }
        (None, Some(new)) => list.push(table_of(new)),
        (None, None) => {}
    }
    save_document(file, &document)
}

fn list_of(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    document
        .entry(KEY)
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| trf("{} is not a table", &[KEY]))
}

fn table_of(command: &QuickCommand) -> Table {
    let mut table = Table::new();
    table.insert("label", value(&command.label));
    match command.action {
        QuickAction::TerminalCommand => {
            table.insert("command", value(&command.command));
            if !command.append_enter {
                table.insert("append_enter", value(false));
            }
        }
        QuickAction::AgentPrompt => {
            table.insert("action", value("agent-prompt"));
            if let Some(agent) = &command.agent {
                table.insert("agent", value(agent));
            }
            table.insert("prompt", value(&command.prompt));
        }
    }
    if let Some(repository) = &command.repository {
        table.insert("repository", value(repository.to_string_lossy().as_ref()));
    }
    table
}

impl Workbench {
    pub fn set_quick_commands(&mut self, commands: Vec<QuickCommand>) {
        self.quick.commands = commands;
    }

    /// The project of the workspace that is shown, by its primary checkout.
    fn quick_project(&self) -> Option<PathBuf> {
        let path = self.workspace().path.as_ref()?;
        self.sidebar
            .projects
            .iter()
            .find(|project| project.worktrees.iter().any(|w| &w.path == path))
            .map(|project| project.repository.path.clone())
    }

    /// The saved commands that are offered here.
    pub(super) fn quick_here(&self) -> Vec<QuickCommand> {
        let project = self.quick_project();
        let commands = self.quick.commands.iter();
        commands
            .filter(|command| command.complete() && command.offered_in(project.as_deref()))
            .cloned()
            .collect()
    }

    /// Run it in a new tab: a command for the shell always with its Enter, a prompt by starting its agent.
    pub(super) fn run_quick_command(
        &mut self,
        command: &QuickCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = None;
        match command.action {
            QuickAction::TerminalCommand => {
                self.open_shell_tab(window, cx);
                if let Some(view) = self.active_view() {
                    let agents = self.reader(None);
                    enter_when_shell_ready(
                        view.downgrade(),
                        command.input(true),
                        agents,
                        window,
                        cx,
                    );
                }
            }
            QuickAction::AgentPrompt => {
                let launches = self.launches();
                let chosen = launches.into_iter().find(|l| l.key == command.agent);
                let Some(mut launch) = chosen else {
                    let agent = command.agent.clone().unwrap_or_default();
                    self.sidebar.report(trf("{} is not installed", &[&agent]));
                    cx.notify();
                    return;
                };
                launch.prompt = Some(command.prompt.clone());
                self.start_agent(launch, window, cx);
            }
        }
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(command.label.clone());
        }
        self.remember();
        cx.notify();
    }

    /// Enter it into the shell of the pane that has the keys.
    fn insert_quick_command(
        &mut self,
        command: &QuickCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.active_view() {
            let text = command.input(command.append_enter);
            view.read(cx).send_bytes(text.into_bytes());
        }
        self.focus_active(window, cx);
    }

    /// The button of the tab bar of `group` with the saved commands, and their menu while it is open there.
    pub(super) fn quick_button(&self, group: Id, cx: &Context<Self>) -> impl IntoElement + use<> {
        let panel = self
            .quick
            .menu
            .as_ref()
            .filter(|menu| menu.at == Some(group))
            .map(|menu| menu.panel.clone());
        let workbench = cx.weak_entity();
        let trigger = Button::new("quick-commands")
            .debug_selector(|| "quick-commands".to_owned())
            .ghost()
            .small()
            .icon(IconName::Zap)
            .tooltip(tr("Quick Commands"));
        Popover::new(("quick-commands-menu", group))
            .open(panel.is_some())
            .on_open_change(move |open, window, cx| {
                let _ = workbench.update(cx, |this, cx| {
                    if *open {
                        this.open_quick_menu(Some(group), window, cx);
                    } else {
                        this.close_quick_menu(window, cx);
                    }
                });
            })
            .trigger(trigger)
            .when_some(panel, |popover, panel| {
                popover
                    .track_focus(&panel.focus_handle(cx))
                    .content(move |_, _, _| panel.clone())
            })
    }

    pub(super) fn close_quick_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick.menu.take().is_some() {
            // The form of a new command keeps the keyboard it was given.
            if self.quick.form.is_none() {
                self.focus_active(window, cx);
            }
            cx.notify();
        }
    }

    /// Open the menu under the button of the group `at`, or without one under the tab bar.
    pub(super) fn open_quick_menu(
        &mut self,
        at: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let commands = self.quick_here();
        let workbench = cx.weak_entity();
        let panel = cx.new(|cx| QuickPanel::new(commands, workbench, window, cx));
        let dismissed = cx.subscribe_in(&panel, window, |this, _, _: &DismissEvent, window, cx| {
            this.close_quick_menu(window, cx);
        });
        panel.focus_handle(cx).focus(window, cx);
        self.quick.menu = Some(Menu {
            panel,
            at,
            _dismissed: dismissed,
        });
        cx.notify();
    }

    /// The submenu of a right click on a terminal.
    pub(super) fn quick_pane_menu(workbench: WeakEntity<Self>) -> Extra {
        Rc::new(move |menu, window, cx| {
            let Some(this) = workbench.upgrade() else {
                return menu;
            };
            let commands = this.read(cx).quick_here();
            let workbench = workbench.clone();
            menu.submenu(tr("Quick Commands"), window, cx, move |menu, _, _| {
                Self::quick_pane_entries(&workbench, &commands, menu)
            })
        })
    }

    fn quick_pane_entries(
        workbench: &WeakEntity<Self>,
        commands: &[QuickCommand],
        menu: PopupMenu,
    ) -> PopupMenu {
        let menu = if commands.is_empty() {
            menu.label(tr("No quick commands"))
        } else {
            commands.iter().fold(menu, |menu, command| {
                let workbench = workbench.clone();
                let command = command.clone();
                let label = command.label.clone();
                menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        if command.action == QuickAction::TerminalCommand {
                            this.insert_quick_command(&command, window, cx);
                        } else {
                            this.run_quick_command(&command, window, cx);
                        }
                    });
                }))
            })
        };
        let add = workbench.clone();
        menu.separator()
            .item(
                PopupMenuItem::new(tr("Add Quick Command…")).on_click(move |_, window, cx| {
                    let _ = add.update(cx, |this, cx| this.open_quick_form(None, window, cx));
                }),
            )
    }

    pub(super) fn open_quick_form(
        &mut self,
        edited: Option<QuickCommand>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = edited.clone().unwrap_or_default();
        let label = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("Start dev server"))
                .default_value(draft.label.clone())
        });
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .default_value(draft.body().to_owned())
        });
        // Whether it can be saved follows what is typed.
        let changed = |_: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        };
        let events = [
            cx.subscribe(&label, move |this, _, event, cx| changed(this, event, cx)),
            cx.subscribe(&text, move |this, _, event, cx| changed(this, event, cx)),
        ];
        self.quick.said = None;
        self.quick.form = Some(Form {
            edited,
            draft,
            label,
            text,
            _events: events,
        });
        self.focus_quick_form(window, cx);
        cx.notify();
    }

    /// Give the keys to the dialog, when it is open.
    pub(super) fn focus_quick_form(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(form) = &self.quick.form else {
            return false;
        };
        form.label.update(cx, |label, cx| label.focus(window, cx));
        true
    }

    fn close_quick_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.form = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The command as the dialog has it now.
    fn drafted(&self, cx: &App) -> Option<QuickCommand> {
        let form = self.quick.form.as_ref()?;
        let mut command = form.draft.clone();
        command.label = form.label.read(cx).value().to_string();
        let text = form.text.read(cx).value().to_string();
        match command.action {
            QuickAction::TerminalCommand => command.command = text,
            QuickAction::AgentPrompt => command.prompt = text,
        }
        Some(command.tidied())
    }

    pub(super) fn save_quick_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self.drafted(cx).filter(QuickCommand::complete) else {
            return;
        };
        let edited = self.quick.form.as_ref().and_then(|f| f.edited.clone());
        if self.put_quick(edited.as_ref(), Some(&command), cx) {
            self.close_quick_form(window, cx);
        }
    }

    /// Change the list in the file and in the window. Says whether it is done.
    fn put_quick(
        &mut self,
        old: Option<&QuickCommand>,
        new: Option<&QuickCommand>,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        let Some(files) = self.settings_files() else {
            return false;
        };
        let done = if managed(&files.managed, KEY) {
            Err(tr("Fixed by the administrator").to_owned())
        } else {
            store(&files.user, old, new)
                .and_then(|()| Config::load_from(Some(&files.user), &files.managed))
        };
        match done {
            Ok(config) => {
                self.quick.commands = config.quick_commands;
                self.quick.said = None;
                true
            }
            Err(error) => {
                self.quick.said = Some(error.into());
                false
            }
        }
    }

    pub(super) fn ask_to_delete_quick(
        &mut self,
        command: QuickCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines = vec![
            Line::Text(tr("This quick command will be removed from your saved list.").to_owned()),
            Line::Warning(command.label.clone()),
            Line::Item(command.body().to_owned()),
        ];
        let delete = Choice::new(
            "confirm-delete-quick",
            "Delete",
            true,
            move |this, _, cx| {
                this.put_quick(Some(&command), None, cx);
            },
        );
        let asked = Confirmation::new(tr("Delete").to_owned(), lines, vec![delete], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The title of the dialog, and its content.
    pub(super) fn quick_form_view(&self, cx: &Context<Self>) -> Option<(&'static str, AnyElement)> {
        let form = self.quick.form.as_ref()?;
        let title = if form.edited.is_some() {
            tr("Edit Quick Command")
        } else {
            tr("Add Quick Command")
        };
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let action = form.draft.action;
        let actions = [
            (QuickAction::TerminalCommand, "Terminal Command"),
            (QuickAction::AgentPrompt, "Agent Prompt"),
        ]
        .map(|(one, said)| {
            chip(
                ("quick-action", one as usize),
                tr(said).into(),
                one == action,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(form) = &mut this.quick.form {
                    form.draft.action = one;
                    cx.notify();
                }
            }))
        });
        let complete = self.drafted(cx).is_some_and(|c| c.complete());
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_quick_form(window, cx);
                }
            }))
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Saved items appear in the tab bar menu for one-click run.",
            )))
            .child(heading("Label"))
            .child(Input::new(&form.label))
            .child(heading("Action"))
            .child(div().flex().gap_1().children(actions))
            .children((action == QuickAction::AgentPrompt).then(|| self.quick_agents(form, cx)))
            .child(heading(if action == QuickAction::AgentPrompt {
                "Agent Prompt"
            } else {
                "Command"
            }))
            .child(Textarea::new(&form.text))
            .children((action == QuickAction::TerminalCommand).then(|| Self::quick_enter(form, cx)))
            .child(heading("Scope"))
            .child(self.quick_scopes(form, cx))
            .children(self.quick.said.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("quick-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_quick_form(window, cx)),
                    ))
                    .child(
                        button("quick-save", tr("Save"), true, cx)
                            .debug_selector(|| "quick-save".to_owned())
                            .when(!complete, |b| b.opacity(0.5))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_quick_form(window, cx);
                            })),
                    ),
            );
        Some((title, body.into_any_element()))
    }

    fn quick_agents(&self, form: &Form, cx: &Context<Self>) -> Div {
        let agents = self.launches().into_iter().filter(|l| l.key.is_some());
        let chips = agents.enumerate().map(|(at, launch)| {
            let chosen = form.draft.agent == launch.key;
            let key = launch.key;
            chip(("quick-agent", at), launch.name.into(), chosen, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = &mut this.quick.form {
                        form.draft.agent.clone_from(&key);
                        cx.notify();
                    }
                },
            ))
        });
        div().flex().flex_wrap().gap_1().children(chips)
    }

    fn quick_enter(form: &Form, cx: &Context<Self>) -> Stateful<Div> {
        let on = form.draft.append_enter;
        let said = if on {
            "Submit immediately instead of only inserting text."
        } else {
            "Insert in the current terminal and wait for Enter."
        };
        div()
            .id("quick-enter")
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .child(
                div().flex_1().child(tr("Append Enter")).child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr(said)),
                ),
            )
            .child(switch(on, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.quick.form {
                    form.draft.append_enter = !form.draft.append_enter;
                    cx.notify();
                }
            }))
    }

    /// Every project, or one of them.
    fn quick_scopes(&self, form: &Form, cx: &Context<Self>) -> Div {
        let projects = self.sidebar.projects.iter().map(|project| {
            let name = project.repository.name.clone();
            (
                Some(project.repository.path.clone()),
                SharedString::from(name),
            )
        });
        let mut scopes = vec![(None, SharedString::from(tr("Global")))];
        scopes.extend(projects);
        // A project that left the list keeps its command until another is chosen.
        let own = &form.draft.repository;
        if scopes.iter().all(|(path, _)| path != own) {
            scopes.push((own.clone(), tr("Missing project").into()));
        }
        let chips = scopes.into_iter().enumerate().map(|(at, (path, name))| {
            let chosen = &path == own;
            chip(("quick-scope", at), name, chosen, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = &mut this.quick.form {
                        form.draft.repository.clone_from(&path);
                        cx.notify();
                    }
                },
            ))
        });
        div().flex().flex_wrap().gap_1().children(chips)
    }

    /// The list of the section of the settings, of the commands that have `sought`.
    pub(super) fn quick_card(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let listed = |command: &QuickCommand| {
            let scope = self.quick.scope.as_ref();
            scope.is_none_or(|scope| scope.contains(&command.repository))
        };
        let matches = |command: &QuickCommand| {
            sought.is_empty()
                || command.label.to_lowercase().contains(sought)
                || command.body().to_lowercase().contains(sought)
        };
        let rows: Vec<Div> = self
            .quick
            .commands
            .iter()
            .enumerate()
            .filter(|(_, command)| listed(command) && matches(command))
            .map(|(at, command)| self.quick_row(at, command, cx))
            .collect();
        let title_matches = tr("Quick Commands").to_lowercase().contains(sought);
        if rows.is_empty() && !title_matches {
            return None;
        }
        let empty = rows.is_empty().then(|| {
            let said = if self.quick.commands.is_empty() {
                "No quick commands saved."
            } else {
                "No commands match this search."
            };
            div()
                .p_4()
                .text_color(cx.theme().muted_foreground)
                .child(tr(said))
        });
        let add = button("quick-add", tr("Add Command"), false, cx)
            .debug_selector(|| "quick-add".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.add_listed_quick(window, cx)));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("Quick Commands")),
                        )
                        .child(add),
                )
                .child(div().text_color(cx.theme().muted_foreground).child(tr(
                    "Run them from the Quick Commands button in the tab bar, or right-click inside any terminal.",
                )))
                .children(self.quick.said.clone())
                .child(self.quick_scope_filter(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .children(rows)
                        .children(empty),
                ),
        )
    }

    /// The dialog of a new command, for what the settings list.
    fn add_listed_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repository = new_in(self.quick.scope.as_ref(), self.quick_project());
        self.open_quick_form(None, window, cx);
        if let Some(form) = &mut self.quick.form {
            form.draft.repository = repository;
        }
    }

    /// Every scope that can be listed, with its name: the commands of every project first.
    fn listable_scopes(&self) -> Vec<(Option<PathBuf>, String)> {
        let projects = self.sidebar.projects.iter().map(|project| {
            let repository = &project.repository;
            (Some(repository.path.clone()), repository.name.clone())
        });
        std::iter::once((None, tr("Global").to_owned()))
            .chain(projects)
            .collect()
    }

    /// The button that says what is listed, and the list to tick.
    fn quick_scope_filter(&self, cx: &Context<Self>) -> Div {
        let said = self.quick.scope.as_ref().map_or_else(
            || tr("All commands").to_owned(),
            |chosen| {
                let scopes = self.listable_scopes();
                let mut projects = scopes
                    .iter()
                    .filter(|(key, _)| key.is_some() && chosen.contains(key))
                    .map(|(_, name)| name.clone());
                let mut parts = Vec::new();
                if chosen.contains(&None) {
                    parts.push(tr("Global").to_owned());
                }
                if let Some(first) = projects.next() {
                    let more = projects.count();
                    parts.push(if more > 0 {
                        format!("{first} +{more}")
                    } else {
                        first
                    });
                }
                if parts.is_empty() {
                    tr("None").to_owned()
                } else {
                    parts.join(", ")
                }
            },
        );
        let workbench = cx.weak_entity();
        let trigger = Button::new("quick-scope")
            .debug_selector(|| "quick-scope".to_owned())
            .label(said)
            .outline()
            .small();
        div()
            .flex()
            .child(
                Popover::new("quick-scope-menu")
                    .trigger(trigger)
                    .content(move |_, _, cx| {
                        let rows = workbench
                            .upgrade()
                            .map(|this| this.update(cx, |this, cx| this.quick_scope_rows(cx)));
                        div().children(rows)
                    }),
            )
    }

    fn quick_scope_rows(&self, cx: &Context<Self>) -> Div {
        let scope = self.quick.scope.as_ref();
        let row = |id: usize, ticked: bool, name: String| {
            div()
                .id(("quick-scope-row", id))
                .debug_selector(move || format!("quick-scope-{id}"))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().muted))
                .child(
                    div()
                        .w_3()
                        .children(ticked.then(|| Icon::new(IconName::Check).size_3())),
                )
                .child(name)
        };
        let all = row(0, scope.is_none(), tr("All commands").to_owned()).on_click(cx.listener(
            |this, _, _, cx| {
                // Ticked already, it leaves those of every project rather than nothing.
                this.quick.scope = match this.quick.scope {
                    None => Some(Scopes::from([None])),
                    Some(_) => None,
                };
                cx.notify();
            },
        ));
        let each = self
            .listable_scopes()
            .into_iter()
            .enumerate()
            .map(|(at, (key, name))| {
                let ticked = scope.is_none_or(|scope| scope.contains(&key));
                row(at + 1, ticked, name).on_click(cx.listener(move |this, _, _, cx| {
                    let all = this
                        .listable_scopes()
                        .into_iter()
                        .map(|(key, _)| key)
                        .collect();
                    this.quick.scope = toggled(this.quick.scope.as_ref(), &all, key.as_ref());
                    cx.notify();
                }))
            });
        div()
            .flex()
            .flex_col()
            .min_w(px(220.))
            .text_sm()
            .child(all)
            .children(each)
    }

    fn quick_row(&self, at: usize, command: &QuickCommand, cx: &Context<Self>) -> Div {
        let scope = command.repository.as_ref().map_or_else(
            || tr("Global").to_owned(),
            |path| {
                let project = self
                    .sidebar
                    .projects
                    .iter()
                    .find(|p| &p.repository.path == path);
                project.map_or_else(
                    || tr("Missing project").to_owned(),
                    |p| p.repository.name.clone(),
                )
            },
        );
        let (body, mode) = match command.action {
            QuickAction::AgentPrompt => (
                format!(
                    "{}: {}",
                    command.agent.clone().unwrap_or_default(),
                    command.prompt
                ),
                "Agent",
            ),
            QuickAction::TerminalCommand if command.append_enter => {
                (command.command.clone(), "Enter")
            }
            QuickAction::TerminalCommand => (command.command.clone(), "Insert"),
        };
        let action = |id: &'static str, label: &'static str| {
            div()
                .id((id, at))
                .debug_selector(move || format!("{id}-{at}"))
                .px_1()
                .cursor_pointer()
                .child(tr(label))
        };
        let (edited, copied, deleted) =
            (command.clone(), command.body().to_owned(), command.clone());
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(command.label.clone())
                            .child(div().text_color(cx.theme().muted_foreground).child(scope)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(body.replace('\n', " ")),
                    ),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr(mode)),
            )
            .child(action("quick-edit", "Edit").on_click(cx.listener(
                move |this, _, window, cx| this.open_quick_form(Some(edited.clone()), window, cx),
            )))
            .child(action("quick-copy", "Copy").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            }))
            .child(action("quick-delete", "Delete").on_click(cx.listener(
                move |this, _, window, cx| this.ask_to_delete_quick(deleted.clone(), window, cx),
            )))
    }
}

/// One of the values that can be chosen in the dialog.
pub(super) fn chip(
    id: (&'static str, usize),
    said: SharedString,
    chosen: bool,
    cx: &Context<Workbench>,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .when(chosen, |chip| {
            chip.bg(cx.theme().secondary)
                .font_weight(FontWeight::MEDIUM)
        })
        .child(said)
}

#[cfg(test)]
mod tests {
    use super::{Config, QuickCommand, store};

    fn command(label: &str) -> QuickCommand {
        QuickCommand {
            label: label.to_owned(),
            command: format!("echo {label}\necho two"),
            ..QuickCommand::default()
        }
    }

    #[test]
    fn one_entry_is_changed_and_the_rest_of_the_file_stays() {
        let root = std::env::temp_dir().join(format!("orcxide-quick-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("config.toml");
        std::fs::write(
            &file,
            "# mine\nautosave = true\n\n# first\n[[quick_commands]]\nlabel = \"a\"\ncommand = \"echo a\\necho two\"\n",
        )
        .expect("write");
        store(&file, None, Some(&command("b"))).expect("added");
        let changed = QuickCommand {
            append_enter: false,
            ..command("c")
        };
        store(&file, Some(&command("a")), Some(&changed)).expect("changed");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(
            text.starts_with("# mine\nautosave = true\n\n# first\n"),
            "{text}"
        );
        let read = Config::parse(&text).expect("valid").quick_commands;
        assert_eq!(read, [changed.clone(), command("b")]);
        // What is no longer there is not guessed at.
        assert!(store(&file, Some(&command("a")), None).is_err());
        store(&file, Some(&changed), None).expect("removed");
        let text = std::fs::read_to_string(&file).expect("read");
        assert_eq!(
            Config::parse(&text).expect("valid").quick_commands,
            [command("b")]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

mod panel;
#[cfg(test)]
mod scope_tests;
