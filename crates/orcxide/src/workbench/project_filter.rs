// The search field of the projects that the list is limited to, and the chips of the chosen ones, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/renderer/src/components/sidebar/worktree-list/controls/SidebarRepositoryFilterSection.tsx
//   src/renderer/src/components/sidebar/worktree-list/controls/SidebarProjectFilterPanel.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Choosing the projects that the list shows, by searching them.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::sidebar::small;
use crate::i18n::{tr, trf};

/// The panel that is open: its search field.
pub(super) struct Panel {
    input: Entity<InputState>,
    _events: Subscription,
}

/// The ones of `projects` that are not chosen and have `typed` in their name, or else in their path; those named
/// so first, and among them those where it comes earlier.
fn matches<'a>(
    projects: &'a [(PathBuf, String)],
    chosen: &[PathBuf],
    typed: &str,
) -> Vec<&'a (PathBuf, String)> {
    let typed = typed.trim().to_lowercase();
    let mut found: Vec<_> = (projects.iter())
        .filter(|(path, _)| !chosen.contains(path))
        .filter_map(|project| {
            let (path, name) = project;
            let named = name.to_lowercase().find(&typed).map(|at| (0, at));
            let placed = || path.to_string_lossy().to_lowercase().find(&typed);
            let rank = named.or_else(|| placed().map(|at| (1, at)))?;
            Some((rank, project))
        })
        .collect();
    // Stable: equals stay in the order of the list.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, project)| project).collect()
}

/// What the entry of the menu says is chosen.
pub(super) fn said(projects: &[(PathBuf, String)], chosen: &[PathBuf]) -> String {
    let chosen: Vec<&String> = (projects.iter())
        .filter(|(path, _)| chosen.contains(path))
        .map(|(_, name)| name)
        .collect();
    match chosen.as_slice() {
        [] => tr("All projects").to_owned(),
        [one] => (*one).clone(),
        many => trf("{} projects", &[&many.len().to_string()]),
    }
}

impl Workbench {
    /// The projects that the list can be limited to.
    pub(super) fn filterable(&self) -> Vec<(PathBuf, String)> {
        (self.sidebar.projects.iter())
            .filter(|p| !p.repository.settings.hidden)
            .map(|p| (p.repository.path.clone(), p.repository.name.clone()))
            .collect()
    }

    pub(super) fn open_project_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => this.take_first_match(window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.sidebar.project_filter = Some(Panel {
            input,
            _events: events,
        });
        self.name_project_search(window, cx);
        cx.notify();
    }

    /// What the empty search field says, which goes by whether something is chosen.
    fn name_project_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.sidebar.project_filter else {
            return;
        };
        let words = if self.chosen_projects().is_empty() {
            tr("Filter projects...")
        } else {
            tr("Add project...")
        };
        let input = panel.input.clone();
        input.update(cx, |input, cx| input.set_placeholder(words, window, cx));
    }

    fn close_project_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar.project_filter.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// The projects that are chosen and still listed.
    fn chosen_projects(&self) -> Vec<(PathBuf, String)> {
        let chosen = &self.kept.view.list.filters.projects;
        let mut projects = self.filterable();
        projects.retain(|(path, _)| chosen.contains(path));
        projects
    }

    fn take_first_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &self.sidebar.project_filter else {
            return;
        };
        let typed = panel.input.read(cx).value();
        let projects = self.filterable();
        let chosen = &self.kept.view.list.filters.projects;
        let first = matches(&projects, chosen, &typed)
            .first()
            .map(|p| p.0.clone());
        if let Some(path) = first {
            self.choose_project(&path, window, cx);
        }
    }

    fn choose_project(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .kept
            .view
            .list
            .filters
            .projects
            .iter()
            .any(|p| p == path)
        {
            self.filter_project(path.to_owned(), cx);
        }
        if let Some(panel) = &self.sidebar.project_filter {
            let input = panel.input.clone();
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.name_project_search(window, cx);
        cx.notify();
    }

    /// The chosen projects, each with a button that takes it off.
    fn chosen_project_chips(chosen: &[(PathBuf, String)], cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let chips = chosen.iter().enumerate().map(|(at, (path, name))| {
            let path = path.clone();
            div()
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .child(name.clone())
                .child(
                    small(("project-chip", at), IconName::X)
                        .debug_selector(move || format!("project-chip-{at}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.filter_project(path.clone(), cx);
                            this.name_project_search(window, cx);
                        })),
                )
        });
        div().flex().flex_wrap().gap_1().children(chips)
    }

    /// The projects that can still be chosen.
    fn unchosen_project_rows(
        found: Vec<&(PathBuf, String)>,
        cx: &Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let lit = cx.theme().sidebar_accent;
        let rows = found.into_iter().enumerate().map(|(at, (path, name))| {
            let path = path.clone();
            div()
                .id(("filter-project", at))
                .debug_selector(move || format!("filter-project-{at}"))
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .truncate()
                .hover(|row| row.bg(lit))
                .child(name.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_project(&path, window, cx);
                }))
        });
        rows.collect()
    }

    /// The panel, under the button of the options of the list.
    pub(super) fn project_filter_panel(&self, cx: &Context<Self>) -> Option<Div> {
        let panel = self.sidebar.project_filter.as_ref()?;
        let typed = panel.input.read(cx).value();
        let projects = self.filterable();
        let chosen = self.chosen_projects();
        let theme = cx.theme();
        let paths: Vec<PathBuf> = chosen.iter().map(|p| p.0.clone()).collect();
        let found = matches(&projects, &paths, &typed);
        let none = found.is_empty().then(|| {
            let words = if paths.is_empty() {
                tr("No projects match")
            } else {
                tr("No unselected projects match")
            };
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(words)
        });
        let rows = Self::unchosen_project_rows(found, cx);
        let mut heading = tr("Projects").to_owned();
        if !chosen.is_empty() {
            heading = format!("{heading} · {}", chosen.len());
        }
        let clear = (!chosen.is_empty()).then(|| {
            button("clear-projects", tr("Clear"), false, cx)
                .debug_selector(|| "clear-projects".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.arrange_window(|view| view.list.filters.projects.clear(), cx);
                    this.name_project_search(window, cx);
                }))
        });
        Some(
            div()
                .debug_selector(|| "project-filter".to_owned())
                .absolute()
                .left_4()
                .top(px(72.))
                .w(px(260.))
                .occlude()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_md()
                .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                    this.close_project_filter(window, cx);
                }))
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if key == "escape" {
                        cx.stop_propagation();
                        this.close_project_filter(window, cx);
                    } else if key == "backspace"
                        && this
                            .sidebar
                            .project_filter
                            .as_ref()
                            .is_some_and(|panel| panel.input.read(cx).value().is_empty())
                        && let Some((last, _)) = this.chosen_projects().pop()
                    {
                        cx.stop_propagation();
                        this.filter_project(last, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(heading),
                        )
                        .children(clear),
                )
                .child(Self::chosen_project_chips(&chosen, cx))
                .child(Input::new(&panel.input))
                .children(none)
                .child(
                    div()
                        .id("filter-projects")
                        .flex()
                        .flex_col()
                        .max_h(px(192.))
                        .overflow_y_scroll()
                        .children(rows),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{matches, said};

    #[test]
    fn projects_are_found_by_name_before_path_and_chosen_ones_are_left_out() {
        let projects: Vec<(PathBuf, String)> =
            [("/web/api", "tool"), ("/x/web", "web"), ("/y", "my-web")]
                .map(|(path, name)| (PathBuf::from(path), name.to_owned()))
                .into();
        let names = |chosen: &[PathBuf], typed: &str| {
            matches(&projects, chosen, typed)
                .into_iter()
                .map(|p| p.1.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&[], "web"), ["web", "my-web", "tool"]);
        assert_eq!(names(&[PathBuf::from("/x/web")], "WEB"), ["my-web", "tool"]);
        assert_eq!(names(&[], ""), ["tool", "web", "my-web"]);
        assert_eq!(said(&projects, &[]), "All projects");
        assert_eq!(said(&projects, &[PathBuf::from("/y")]), "my-web");
    }
}
