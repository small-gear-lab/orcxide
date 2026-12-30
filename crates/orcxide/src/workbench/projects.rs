// The Projects view of the tasks, what it shows and what it says, follows Orca (https://github.com/stablyai/orca),
// commit f1b336028:
//   src/renderer/src/components/github-project/ProjectViewWrapper.tsx
//   src/renderer/src/components/github-project/picker/ProjectPicker.tsx
//   src/renderer/src/components/github-project/table/ProjectViewList.tsx
//   src/renderer/src/components/github-project/table/columns.ts
//   src/renderer/src/components/github-project/view/ProjectViewToolbar.tsx
//   src/renderer/src/components/github-project/view/ProjectViewStates.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! GitHub Projects among the tasks: a project is chosen, a view of it is shown, and fields are changed.

mod changes;
mod columns;
mod kept;
mod layouts;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::page::nothing;
use super::tours::TourTarget;
use crate::github::Gh;
use crate::github::item::Target;
use crate::github::project_layout::Zoom;
use crate::github::projects::{
    self, Field, ISSUE_TYPE, Layout, PARENT_ISSUE, Project, Reference, Row, Summary, View, grouped,
    parse,
};
use crate::i18n::{tr, trf};
use columns::{GAP, Resizing};
use kept::{Kept, same};

/// The field whose text or choice is being given.
struct Editing {
    item: String,
    field: Field,
    /// None for a field that is chosen from.
    input: Option<(Entity<InputState>, Subscription)>,
}

/// The project that is shown.
struct Opened {
    reference: Reference,
    project: Project,
    view: usize,
    rows: Vec<Row>,
    total: u64,
    search: (Entity<InputState>, Subscription),
    editing: Option<Editing>,
    /// The field for what is to be added.
    adding: Option<(Entity<InputState>, Subscription)>,
}

impl Opened {
    fn view(&self) -> Option<&View> {
        self.project.views.get(self.view)
    }

    /// The address of the view that is shown, which is also how it is kept.
    fn address(&self) -> String {
        self.view().map_or_else(
            || self.project.url.clone(),
            |view| format!("{}/views/{}", self.project.url, view.number),
        )
    }
}

#[derive(Default)]
pub(super) struct Projects {
    /// Shown in place of the pull requests and issues.
    pub(super) shown: bool,
    /// Where the address of a project is typed.
    pasted: Option<(Entity<InputState>, Subscription)>,
    found: Vec<Summary>,
    open: Option<Opened>,
    said: Option<SharedString>,
    /// Tells the last question from those before.
    ticket: u64,
    /// The file that keeps which view was shown last.
    kept: Option<PathBuf>,
    /// The pinned and recent projects and the columns, kept beside it.
    layout: Kept,
    /// The groups of a roadmap that are folded away.
    collapsed: BTreeSet<String>,
    /// Where the time line of a roadmap is scrolled to, and for which view and zoom it was centred.
    timeline: ScrollHandle,
    centred: RefCell<Option<(String, Zoom)>>,
}

impl Workbench {
    /// The file that keeps which view was shown last.
    pub fn set_project_file(&mut self, file: PathBuf) {
        self.projects.layout = Kept::read(&file.with_extension("json"));
        self.projects.kept = Some(file);
    }

    fn projects_gh(&self) -> Gh {
        // What is asked about projects is of no repository.
        let directory = self.tasks.repository.clone();
        self.gh_at(directory.unwrap_or_else(std::env::temp_dir))
    }

    /// The choice between the pull requests and issues and the projects.
    pub(super) fn task_modes(&self, cx: &Context<Self>) -> Div {
        let chosen = self.projects.shown;
        let mode = |id: &'static str, label: &'static str, projects: bool| {
            button(id, label, projects == chosen, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_projects(projects, window, cx);
                }))
        };
        div()
            .flex()
            .gap_1()
            .child(mode("mode-items", tr("Pull requests and issues"), false))
            .child(mode("mode-projects", tr("Projects"), true))
            .relative()
            .child(self.tour_anchor(TourTarget::TaskModes))
    }

    fn show_projects(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.projects.shown = shown;
        cx.notify();
        if !shown || self.projects.open.is_some() {
            return;
        }
        if self.projects.pasted.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder(tr("Paste a project URL or owner/number"))
            });
            let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    match parse(&input.read(cx).value()) {
                        Some(reference) => this.open_project(reference, window, cx),
                        None => {
                            this.projects.said =
                                Some(tr("Expected a project URL or owner/number").into());
                        }
                    }
                    cx.notify();
                }
            });
            self.projects.pasted = Some((input, events));
        }
        let kept = self.projects.kept.as_ref();
        let last = kept.and_then(|file| parse(&fs::read_to_string(file).ok()?));
        match last {
            Some(reference) => self.open_project(reference, window, cx),
            None => self.list_projects(window, cx),
        }
    }

    /// Ask `ask` aside, and give its answer to `take` unless something else was asked since.
    fn ask_projects<T: Send + 'static>(
        &mut self,
        ask: impl FnOnce(&Gh) -> Result<T, String> + Send + 'static,
        take: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let ticket = self.next_id();
        self.projects.ticket = ticket;
        self.projects.said = Some(tr("Asking…").into());
        let gh = self.projects_gh();
        let asking = cx.background_spawn(async move { ask(&gh) });
        cx.spawn_in(window, async move |this, cx| {
            let answer = asking.await;
            // Fails only when the window is gone.
            let _ = this.update_in(cx, |this, window, cx| {
                if this.projects.ticket != ticket {
                    return;
                }
                this.projects.said = None;
                match answer {
                    Ok(answer) => take(this, answer, window, cx),
                    Err(error) => this.projects.said = Some(error.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn list_projects(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.ask_projects(
            projects::list,
            |this, found, _, _| {
                if found.is_empty() {
                    this.projects.said = Some(tr("No projects found.").into());
                }
                this.projects.found = found;
            },
            window,
            cx,
        );
    }

    fn open_project(&mut self, reference: Reference, window: &Window, cx: &mut Context<Self>) {
        let asked = reference.clone();
        self.ask_projects(
            move |gh| projects::open(gh, &asked),
            move |this, project, window, cx| {
                let wanted = reference.view;
                let views = &project.views;
                let view = views
                    .iter()
                    .position(|view| Some(view.number) == wanted)
                    .or_else(|| views.iter().position(|view| view.layout == Layout::Table))
                    .unwrap_or_default();
                let search = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(tr("GitHub search, e.g. assignee:@me is:open"))
                });
                let events = cx.subscribe_in(&search, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.read_rows(window, cx);
                    }
                });
                this.projects.open = Some(Opened {
                    reference,
                    project,
                    view,
                    rows: Vec::new(),
                    total: 0,
                    search: (search, events),
                    editing: None,
                    adding: None,
                });
                this.remember_opened();
                this.choose_view(view, window, cx);
            },
            window,
            cx,
        );
    }

    /// Put the project that was just opened first among the recent ones.
    fn remember_opened(&mut self) {
        let Some(open) = &self.projects.open else {
            return;
        };
        self.projects.layout.opened(Summary {
            owner: open.reference.owner.clone(),
            organization: open.project.url.contains("/orgs/"),
            number: open.reference.number,
            title: open.project.title.clone(),
        });
        self.save_projects();
    }

    fn pin_project(&mut self, project: Summary, cx: &mut Context<Self>) {
        self.projects.layout.pin(project);
        self.save_projects();
        cx.notify();
    }

    /// Show another view of the project, with the filter it keeps.
    fn choose_view(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.projects.open else {
            return;
        };
        open.view = at;
        open.rows.clear();
        open.total = 0;
        open.editing = None;
        let Some(view) = open.project.views.get(at) else {
            self.projects.said = Some(tr("No views found.").into());
            return;
        };
        let filter = view.filter.clone();
        let search = open.search.0.clone();
        search.update(cx, |input, cx| input.set_value(filter, window, cx));
        if let Some(file) = &self.projects.kept {
            // Without it the view is only chosen again.
            let _ = file
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(file, open.address()));
        }
        self.read_rows(window, cx);
    }

    /// Ask for the items that the search lets through.
    fn read_rows(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(open) = &self.projects.open else {
            return;
        };
        let project = open.project.id.clone();
        let filter = open.search.0.read(cx).value().to_string();
        self.ask_projects(
            move |gh| projects::rows(gh, &project, &filter),
            |this, (rows, total), _, _| {
                if let Some(open) = &mut this.projects.open {
                    open.rows = rows;
                    open.total = total;
                }
            },
            window,
            cx,
        );
    }

    /// Ask anew for the project that is shown, with its views and fields, or for the list of them.
    pub(super) fn refresh_projects(&mut self, window: &Window, cx: &mut Context<Self>) {
        match &self.projects.open {
            Some(open) => {
                let mut reference = open.reference.clone();
                reference.view = open.view().map(|view| view.number);
                self.open_project(reference, window, cx);
            }
            None => self.list_projects(window, cx),
        }
    }

    fn close_project(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.projects.open = None;
        if let Some(file) = &self.projects.kept {
            let _ = fs::remove_file(file);
        }
        self.list_projects(window, cx);
    }

    /// Start to give the field of an item another value.
    fn edit_cell(
        &mut self,
        item: String,
        field: Field,
        now: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if field.data_type == ISSUE_TYPE {
            let row = self
                .projects
                .open
                .as_ref()
                .and_then(|open| open.rows.iter().find(|row| row.id == item));
            let repository = row.map(|row| row.url.clone()).and_then(|url| {
                let target = Target::of(&url)?;
                Some(format!("{}/{}", target.owner, target.name))
            });
            if let Some(repository) = repository {
                self.offer_types(item, field, repository, window, cx);
            }
            return;
        }
        let input = field.choices.is_empty().then(|| {
            let input = cx.new(|cx| {
                let mut input = InputState::new(window, cx);
                input.set_value(now, window, cx);
                input
            });
            input.update(cx, |input, cx| input.focus(window, cx));
            let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let new = input.read(cx).value().to_string();
                    this.give(new, window, cx);
                }
            });
            (input, events)
        });
        if let Some(open) = &mut self.projects.open {
            open.editing = Some(Editing { item, field, input });
        }
        cx.notify();
    }

    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.projects.open {
            open.editing = None;
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Send the value of the field that is edited; nothing takes it away.
    fn give(&mut self, new: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.projects.open else {
            return;
        };
        let Some(editing) = open.editing.take() else {
            return;
        };
        if editing.field.data_type == ISSUE_TYPE {
            return self.ask_type(&editing, new, window, cx);
        }
        let project = open.project.id.clone();
        self.ask_projects(
            move |gh| projects::set(gh, &project, &editing.item, &editing.field, &new),
            |this, (), window, cx| this.read_rows(window, cx),
            window,
            cx,
        );
    }

    pub(super) fn projects_view(&self, cx: &Context<Self>) -> AnyElement {
        let page = div()
            .id("tasks")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .p_4()
            .gap_2()
            .text_sm()
            .child(Self::page_heading(
                tr("Tasks"),
                self.projects
                    .open
                    .as_ref()
                    .map_or(self.projects.found.len(), |open| open.rows.len()),
                cx,
            ))
            .child(self.task_modes(cx));
        let said = self.projects.said.clone();
        let Some(open) = &self.projects.open else {
            return page
                .children(self.project_picker(cx))
                .children(said)
                .into_any_element();
        };
        let url = open.address();
        let heading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                button("project-choose", tr("Choose a project"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.close_project(window, cx))),
            )
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(open.project.title.clone()),
            )
            .child(div().flex_1())
            .children(self.columns_menu(cx))
            .child(
                button("project-add", tr("Add item"), open.adding.is_some(), cx)
                    .debug_selector(|| "project-add".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_adding(window, cx))),
            )
            .child(
                button("project-web", tr("Open view in GitHub"), false, cx)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        let views = open.project.views.iter().enumerate().map(|(at, view)| {
            button(("project-view", at), view.name.clone(), at == open.view, cx)
                .debug_selector(move || format!("project-view-{at}"))
                .on_click(cx.listener(move |this, _, window, cx| this.choose_view(at, window, cx)))
        });
        let page = page
            .child(heading)
            .child(div().flex().flex_wrap().gap_1().children(views))
            .child(Input::new(&open.search.0));
        let view = open.view();
        let empty = view.is_some() && said.is_none() && open.rows.is_empty();
        let more = u64::try_from(open.rows.len()).is_ok_and(|shown| shown < open.total);
        page.children(said)
            .children(empty.then(|| nothing(tr("This view has no items yet."), cx)))
            .children(self.adding_row(cx))
            .children(Self::project_editor(open, cx))
            .children(
                view.filter(|_| !open.rows.is_empty())
                    .map(|view| match view.layout {
                        Layout::Table => self.project_table(open, cx).into_any_element(),
                        Layout::Board => self.project_board(open, view, cx).into_any_element(),
                        Layout::Roadmap => self.project_roadmap(open, view, cx).into_any_element(),
                    }),
            )
            .children(more.then(|| {
                trf(
                    "Showing {} of {} items",
                    &[&open.rows.len().to_string(), &open.total.to_string()],
                )
            }))
            .into_any_element()
    }

    /// The projects of the account, and the field for the address of one.
    fn project_picker(&self, cx: &Context<Self>) -> Option<Div> {
        let (input, _) = self.projects.pasted.as_ref()?;
        let layout = &self.projects.layout;
        let pinned = |project: &Summary| layout.pinned.iter().any(|held| same(held, project));
        let recent: Vec<&Summary> = layout.recent.iter().filter(|p| !pinned(p)).collect();
        let listed = layout
            .pinned
            .iter()
            .enumerate()
            .map(|(at, p)| ((at == 0).then(|| tr("Pinned")), p))
            .chain(
                recent
                    .iter()
                    .enumerate()
                    .map(|(at, p)| ((at == 0).then(|| tr("Recent")), *p)),
            )
            .chain(
                self.projects
                    .found
                    .iter()
                    .enumerate()
                    .map(|(at, p)| ((at == 0).then(|| tr("Browse all")), p)),
            );
        let found = listed.enumerate().map(|(at, (heading, project))| {
            let reference = Reference {
                owner: project.owner.clone(),
                organization: Some(project.organization),
                number: project.number,
                view: None,
            };
            let kept = project.clone();
            let label = if pinned(project) {
                tr("Unpin")
            } else {
                tr("Pin")
            };
            let pin = button(("project-pin", at), label, false, cx)
                .debug_selector(move || format!("project-pin-{at}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The row under it would open the project.
                    cx.stop_propagation();
                    this.pin_project(kept.clone(), cx);
                }));
            let row = div()
                .id(("project", at))
                .debug_selector(move || format!("project-{at}"))
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().muted))
                .child(div().child(project.title.clone()))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("{}/{}", project.owner, project.number)),
                )
                .child(div().flex_1())
                .child(pin)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_project(reference.clone(), window, cx);
                }));
            div()
                .flex()
                .flex_col()
                .children(heading.map(|heading| {
                    div()
                        .px_2()
                        .pt_2()
                        .text_color(cx.theme().muted_foreground)
                        .child(heading)
                }))
                .child(row)
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(tr("Choose a project")),
                )
                .child(Input::new(input))
                .child(
                    div()
                        .id("project-list")
                        .max_h(px(480.))
                        .overflow_y_scroll()
                        .children(found),
                ),
        )
    }

    /// The choices or the field of the value that is being given, above the table.
    fn project_editor(open: &Opened, cx: &Context<Self>) -> Option<Div> {
        let editing = open.editing.as_ref()?;
        let title = open
            .rows
            .iter()
            .find(|row| row.id == editing.item)
            .map_or_default(|row| row.title.clone());
        let choices = editing
            .field
            .choices
            .iter()
            .enumerate()
            .map(|(at, (id, name))| {
                let id = id.clone();
                button(("project-choice", at), name.clone(), false, cx)
                    .debug_selector(move || format!("project-choice-{at}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.give(id.clone(), window, cx);
                    }))
            });
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.stop_editing(window, cx);
                    }
                }))
                .child(format!("{title} · {}", editing.field.name))
                .children(choices)
                .children(
                    editing
                        .input
                        .as_ref()
                        .map(|(input, _)| div().w_64().child(Input::new(input))),
                )
                .child(button("project-clear", tr("Clear"), false, cx).on_click(
                    cx.listener(|this, _, window, cx| this.give(String::new(), window, cx)),
                ))
                .child(
                    button("project-cancel", tr("Cancel"), false, cx)
                        .on_click(cx.listener(|this, _, window, cx| this.stop_editing(window, cx))),
                ),
        )
    }

    /// The items under the columns of the view, grouped and sorted as it says.
    fn project_table(&self, open: &Opened, cx: &Context<Self>) -> Stateful<Div> {
        let Some(view) = open.view() else {
            return div().id("project-table");
        };
        let line = || {
            div()
                .flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
        };
        let columns = columns::shown(&self.projects.layout, open);
        let cell = |width: f32| div().w(px(width)).flex_none().truncate();
        let header = line()
            .text_color(cx.theme().muted_foreground)
            .children(columns.iter().map(|&(at, field, width)| {
                let resizing = Resizing {
                    field: field.id.clone(),
                };
                cell(width)
                    .flex()
                    .justify_between()
                    .child(div().truncate().child(field.name.clone()))
                    .child(
                        div()
                            .id(("column-edge", at))
                            .debug_selector(move || format!("column-edge-{at}"))
                            .flex_none()
                            .w(px(6.))
                            .min_h(px(16.))
                            .cursor_col_resize()
                            .border_r_2()
                            .border_color(cx.theme().border)
                            .on_drag(resizing, |_, _, _, cx| cx.new(|_| gpui_kit::Empty)),
                    )
            }));
        let mut number = 0;
        let mut lines = vec![header.into_any_element()];
        for (heading, rows) in grouped(view, &open.rows) {
            if let Some(heading) = heading {
                lines.push(
                    line()
                        .bg(cx.theme().muted)
                        .font_weight(FontWeight::BOLD)
                        .child(format!("{heading} · {}", rows.len()))
                        .into_any_element(),
                );
            }
            for row in rows {
                number += 1;
                let cells = columns.iter().map(|&(at, field, width)| {
                    Self::project_cell((number, at), row, field, cell(width), cx)
                });
                lines.push(line().children(cells).into_any_element());
            }
        }
        let wide = columns
            .iter()
            .fold(2. * GAP, |wide, (_, _, width)| wide + width + GAP);
        div()
            .id("project-table")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .child(
                div()
                    .id("project-rows")
                    .w(px(wide))
                    .flex()
                    .flex_col()
                    .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Resizing>, _, cx| {
                        let field = event.drag(cx).field.clone();
                        let at = event.event.position.x - event.bounds.left();
                        this.resize_column(&field, at.into(), cx);
                    }))
                    .on_drop(cx.listener(|this, _: &Resizing, _, _| this.save_projects()))
                    .children(lines),
            )
    }

    /// One field of one item. The title opens the item; a field that can be changed here is pressed for that.
    fn project_cell(
        (number, at): (usize, usize),
        row: &Row,
        field: &Field,
        cell: Div,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("cell-{number}-{at}"));
        let selector = move || format!("cell-{number}-{at}");
        let title = field.data_type == "TITLE";
        if title || field.data_type == PARENT_ISSUE {
            let said = if title {
                row.number
                    .map_or_else(|| row.title.clone(), |n| format!("{} #{n}", row.title))
            } else {
                row.cell(field)
                    .map_or_else(|| "—".to_owned(), |cell| cell.text.clone())
            };
            let target = Target::of(if title { &row.url } else { &row.parent });
            return cell
                .id(id)
                .debug_selector(selector)
                .child(said)
                .when_some(target, |cell, target| {
                    cell.cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let directory = this.projects_gh().directory;
                            this.open_item(target.clone(), directory, window, cx);
                        }))
                })
                .into_any_element();
        }
        let now = row.cell(field).map_or_default(|cell| cell.text.clone());
        let said = if now.is_empty() {
            "—".to_owned()
        } else {
            now.clone()
        };
        // Only an issue has a type.
        let kind = field.data_type != ISSUE_TYPE || row.kind == "ISSUE";
        let changes = field.editable() && kind && row.kind != "REDACTED";
        let (item, field) = (row.id.clone(), field.clone());
        cell.id(id)
            .debug_selector(selector)
            .child(said)
            .when(changes, |cell| {
                cell.cursor_pointer()
                    .hover(|cell| cell.bg(cx.theme().muted))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_cell(item.clone(), field.clone(), now.clone(), window, cx);
                    }))
            })
            .into_any_element()
    }
}
