// The filter of the list to jump with by host and project, its menu, its chips and their words are ported from Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/cmd-j/palette-filter.ts
//   src/renderer/src/components/cmd-j/palette-filter-options.ts
//   src/renderer/src/components/cmd-j/PaletteFilterMenu.tsx
//   src/renderer/src/components/cmd-j/PaletteFilterFieldOptions.tsx
//   src/renderer/src/components/cmd-j/PaletteFilterChips.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The hosts and projects that the list to jump with is narrowed to, for as long as it is open.

use std::collections::BTreeSet;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workbench;
use super::palette::{Kind, Target};
use crate::i18n::{tr, trf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Host,
    Project,
}

impl Field {
    const fn heading(self) -> &'static str {
        match self {
            Self::Host => "Hosts",
            Self::Project => "Projects",
        }
    }

    const fn search(self) -> &'static str {
        match self {
            Self::Host => "Filter hosts...",
            Self::Project => "Filter projects...",
        }
    }

    const fn none(self) -> &'static str {
        match self {
            Self::Host => "No matching hosts",
            Self::Project => "No matching projects",
        }
    }

    const fn clear(self) -> &'static str {
        match self {
            Self::Host => "Clear hosts",
            Self::Project => "Clear projects",
        }
    }
}

/// Where something of the list is. The host of this computer is the empty one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Scope {
    pub(super) host: String,
    pub(super) project: Option<String>,
}

/// A host or a project that can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) detail: String,
    /// Its workspaces.
    pub(super) count: usize,
}

#[derive(Debug, Default, Clone)]
pub(super) struct Choices {
    pub(super) hosts: Vec<Choice>,
    pub(super) projects: Vec<Choice>,
}

impl Choices {
    fn of(&self, field: Field) -> &[Choice] {
        match field {
            Field::Host => &self.hosts,
            Field::Project => &self.projects,
        }
    }

    /// One of a kind is nothing to choose between.
    fn fields(&self) -> Vec<Field> {
        [Field::Host, Field::Project]
            .into_iter()
            .filter(|&field| self.of(field).len() > 1)
            .collect()
    }

    /// The choices of a field that have `sought` in their name or detail.
    fn matching(&self, field: Field, sought: &str) -> Vec<&Choice> {
        let sought = sought.trim().to_lowercase();
        let has = |choice: &&Choice| {
            format!("{}\n{}", choice.label, choice.detail)
                .to_lowercase()
                .contains(&sought)
        };
        self.of(field).iter().filter(has).collect()
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Filter {
    hosts: BTreeSet<String>,
    projects: BTreeSet<String>,
}

impl Filter {
    const fn of(&self, field: Field) -> &BTreeSet<String> {
        match field {
            Field::Host => &self.hosts,
            Field::Project => &self.projects,
        }
    }

    const fn of_mut(&mut self, field: Field) -> &mut BTreeSet<String> {
        match field {
            Field::Host => &mut self.hosts,
            Field::Project => &mut self.projects,
        }
    }

    pub(super) fn count(&self) -> usize {
        self.hosts.len() + self.projects.len()
    }

    fn toggle(&mut self, field: Field, id: &str) {
        let chosen = self.of_mut(field);
        if !chosen.remove(id) {
            chosen.insert(id.to_owned());
        }
    }

    /// Whether something there is listed. What has no place, as an action, always is.
    pub(super) fn keeps(&self, scope: Option<&Scope>) -> bool {
        scope.is_none_or(|scope| {
            (self.hosts.is_empty() || self.hosts.contains(&scope.host))
                && (self.projects.is_empty()
                    || scope
                        .project
                        .as_ref()
                        .is_some_and(|project| self.projects.contains(project)))
        })
    }
}

/// The menu of the filter, while it is open.
pub(super) struct Menu {
    /// The field whose choices are listed; nothing while the fields are.
    field: Option<Field>,
    input: Entity<InputState>,
    selected: usize,
    _events: Subscription,
}

impl Workbench {
    /// What the repository of a host is chosen as: the project it is a copy of, as in Orca, else itself.
    fn project_scope(&self, remote: &crate::remotes::Remote) -> String {
        self.project_of_remote(remote).map_or_else(
            || format!("{}\n{}", remote.host, remote.repository.display()),
            |project| project.display().to_string(),
        )
    }

    /// Where a target of the list is, for those that are of a host and a project.
    pub(super) fn scope_of(&self, target: &Target) -> Option<Scope> {
        let local = |path: Option<&std::path::PathBuf>| Scope {
            host: String::new(),
            project: self
                .sidebar
                .projects
                .iter()
                .find(|project| project.worktrees.iter().any(|w| Some(&w.path) == path))
                .map(|project| project.repository.path.display().to_string()),
        };
        match target {
            Target::Workspace(path) => Some(local(Some(path))),
            Target::Host { remote, .. } => Some(Scope {
                host: remote.host.clone(),
                project: Some(self.project_scope(remote)),
            }),
            Target::Tab { workspace, tab } => {
                let workspace = self.workspaces.get(*workspace)?;
                let Some(place) = workspace.tabs.get(*tab).and_then(|tab| tab.host.as_ref()) else {
                    return Some(local(workspace.path.as_ref()));
                };
                let listed = self.hosts.listed.iter().find(|(remote, listed)| {
                    remote.host == place.host
                        && listed.as_ref().is_ok_and(|worktrees| {
                            worktrees
                                .iter()
                                .any(|w| Some(&w.path) == place.directory.as_ref())
                        })
                });
                Some(Scope {
                    host: place.host.clone(),
                    project: listed.map(|(remote, _)| self.project_scope(remote)),
                })
            }
            _ => None,
        }
    }

    /// The hosts and projects there are.
    pub(super) fn filter_choices(&self) -> Choices {
        let mut projects: Vec<Choice> = self
            .sidebar
            .projects
            .iter()
            .map(|project| Choice {
                id: project.repository.path.display().to_string(),
                label: project.repository.name.clone(),
                detail: project.repository.path.display().to_string(),
                count: project.worktrees.len(),
            })
            .collect();
        let mut hosts = vec![Choice {
            id: String::new(),
            label: tr("This computer").to_owned(),
            detail: String::new(),
            count: projects.iter().map(|project| project.count).sum(),
        }];
        for remote in &self.remotes {
            let listed = self.hosts.listed.iter().find(|(known, _)| known == remote);
            let count = listed.map_or(0, |(_, listed)| listed.as_ref().map_or(0, Vec::len));
            let id = self.project_scope(remote);
            if let Some(project) = projects.iter_mut().find(|project| project.id == id) {
                project.count += count;
            } else {
                let name = remote.repository.file_name();
                projects.push(Choice {
                    id,
                    label: name.map_or_else(
                        || remote.repository.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    ),
                    detail: format!("{}:{}", remote.host, remote.repository.display()),
                    count,
                });
            }
            match hosts.iter_mut().find(|host| host.id == remote.host) {
                Some(host) => host.count += count,
                None => hosts.push(Choice {
                    id: remote.host.clone(),
                    label: remote.host.clone(),
                    detail: String::new(),
                    count,
                }),
            }
        }
        projects.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
        Choices { hosts, projects }
    }

    /// Open the menu of the filter, when there is something to choose between and it is not open.
    pub(super) fn open_filter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self
            .palette
            .as_mut()
            .filter(|p| p.kind == Kind::Jump && p.menu.is_none())
        else {
            return;
        };
        let fields = palette.choices.fields();
        let Some(&first) = fields.first() else {
            return;
        };
        let field = (fields.len() == 1).then_some(first);
        let input = cx.new(|cx| InputState::new(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                if let Some(menu) = this.filter_menu_mut() {
                    menu.selected = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => this.press_filter_row(None, window, cx),
            _ => {}
        });
        palette.menu = Some(Menu {
            field,
            input,
            selected: 0,
            _events: events,
        });
        self.enter_field(field, window, cx);
    }

    fn filter_menu_mut(&mut self) -> Option<&mut Menu> {
        self.palette.as_mut()?.menu.as_mut()
    }

    fn enter_field(&mut self, field: Option<Field>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.filter_menu_mut() else {
            return;
        };
        menu.field = field;
        menu.selected = 0;
        let input = menu.input.clone();
        let placeholder = tr(field.map_or("Filter results", Field::search));
        input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_placeholder(placeholder, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Put the menu away, and give the keys back to the list.
    fn close_filter_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        palette.menu = None;
        let input = palette.input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// The rows of the menu: the fields, or the choices of one that fit what is typed.
    fn filter_rows(&self, cx: &App) -> usize {
        let Some((palette, menu)) = self
            .palette
            .as_ref()
            .and_then(|p| Some((p, p.menu.as_ref()?)))
        else {
            return 0;
        };
        menu.field.map_or_else(
            || palette.choices.fields().len(),
            |field| {
                let sought = menu.input.read(cx).value();
                palette.choices.matching(field, &sought).len()
            },
        )
    }

    /// What Return does in the menu, on the selected row or the one that was clicked.
    fn press_filter_row(
        &mut self,
        row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(palette) = &self.palette else {
            return;
        };
        let Some(menu) = &palette.menu else {
            return;
        };
        let row = row.unwrap_or(menu.selected);
        match menu.field {
            None => {
                if let Some(&field) = palette.choices.fields().get(row) {
                    self.enter_field(Some(field), window, cx);
                }
            }
            Some(field) => {
                let sought = menu.input.read(cx).value();
                let chosen = palette.choices.matching(field, &sought);
                if let Some(id) = chosen.get(row).map(|choice| choice.id.clone()) {
                    self.change_filter(cx, |filter| filter.toggle(field, &id));
                }
            }
        }
    }

    pub(super) fn change_filter(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Filter),
    ) {
        if let Some(palette) = &mut self.palette {
            change(&mut palette.filter);
            self.filter(cx);
        }
    }

    /// Escape and the arrows, while the menu is open. Whether the key was taken.
    pub(super) fn filter_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let Some(menu) = self.palette.as_ref().and_then(|p| p.menu.as_ref()) else {
            return false;
        };
        let field = menu.field;
        match key {
            "escape" => {
                let several = self.palette.as_ref().map(|p| p.choices.fields().len());
                if field.is_some() && several == Some(2) {
                    self.enter_field(None, window, cx);
                } else {
                    self.close_filter_menu(window, cx);
                }
            }
            "up" | "down" => {
                let rows = self.filter_rows(cx);
                if let Some(menu) = self.filter_menu_mut()
                    && rows > 0
                {
                    let step = if key == "up" { -1 } else { 1 };
                    menu.selected = super::around(menu.selected, step, rows);
                    cx.notify();
                }
            }
            _ => return false,
        }
        true
    }

    /// The button that opens the menu, when there is something to choose between.
    pub(super) fn palette_filter_button(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref().filter(|p| p.kind == Kind::Jump)?;
        if palette.choices.fields().is_empty() {
            return None;
        }
        let count = palette.filter.count();
        let label = if count == 0 {
            tr("Filter").to_owned()
        } else {
            format!("{} {count}", tr("Filter"))
        };
        let button = text_button("palette-filter", label, cx)
            .flex_none()
            .on_click(cx.listener(|this, _, window, cx| {
                if this.palette.as_ref().is_some_and(|p| p.menu.is_some()) {
                    this.close_filter_menu(window, cx);
                } else {
                    this.open_filter_menu(window, cx);
                }
            }));
        Some(button.into_any_element())
    }

    /// What the list is narrowed to, each of which a press takes away.
    pub(super) fn filter_chips(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        if palette.filter.count() == 0 {
            return None;
        }
        let chips = [Field::Host, Field::Project].into_iter().flat_map(|field| {
            let chosen = palette.filter.of(field).iter();
            chosen.map(move |id| {
                let choice = palette.choices.of(field).iter().find(|c| c.id == *id);
                (
                    field,
                    id.clone(),
                    choice.map_or_else(|| id.clone(), |c| c.label.clone()),
                )
            })
        });
        let row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .pt_1()
            .text_xs()
            .children(chips.enumerate().map(|(at, (field, id, label))| {
                text_button(("palette-chip", at), format!("{label} ✕"), cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.change_filter(cx, |filter| filter.toggle(field, &id));
                    },
                ))
            }))
            .child(
                text_button("palette-clear", tr("Clear all").to_owned(), cx).on_click(cx.listener(
                    |this, _, _, cx| this.change_filter(cx, |filter| *filter = Filter::default()),
                )),
            );
        Some(row.into_any_element())
    }

    /// The menu, in place of what was found.
    pub(super) fn filter_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let palette = self.palette.as_ref()?;
        let menu = palette.menu.as_ref()?;
        let row = |at: usize, text: String, side: String| {
            div()
                .id(("filter-row", at))
                .debug_selector(move || format!("filter-row-{at}"))
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .when(at == menu.selected, |row| row.bg(cx.theme().accent))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .child(div().flex_none().opacity(0.6).child(side))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.press_filter_row(Some(at), window, cx);
                }))
        };
        let body = div().flex().flex_col().child(Input::new(&menu.input));
        let Some(field) = menu.field else {
            let fields = palette.choices.fields().into_iter().enumerate();
            let rows = fields.map(|(at, field)| {
                let chosen = palette.filter.of(field).len();
                let side = if chosen > 0 {
                    trf("{} active", &[&chosen.to_string()])
                } else {
                    palette.choices.of(field).len().to_string()
                };
                row(at, tr(field.heading()).to_owned(), side)
            });
            return Some(body.children(rows).into_any_element());
        };
        let sought = menu.input.read(cx).value();
        let matching = palette.choices.matching(field, &sought);
        let chosen = palette.filter.of(field);
        let first = menu.selected.saturating_sub(ROWS - 1);
        let rows = matching
            .iter()
            .enumerate()
            .skip(first)
            .take(ROWS)
            .map(|(at, choice)| {
                let mark = if chosen.contains(&choice.id) {
                    "☑"
                } else {
                    "☐"
                };
                let detail = if choice.detail.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", choice.detail)
                };
                let text = format!("{mark} {}{detail}", choice.label);
                row(at, text, choice.count.to_string())
            });
        let unchosen: Vec<String> = matching
            .iter()
            .filter(|choice| !chosen.contains(&choice.id))
            .map(|choice| choice.id.clone())
            .collect();
        let all = (!unchosen.is_empty()).then(|| {
            let label = trf("Select all matching ({})", &[&unchosen.len().to_string()]);
            text_button("filter-all", label, cx).on_click(cx.listener(move |this, _, _, cx| {
                let ids = unchosen.clone();
                this.change_filter(cx, |filter| filter.of_mut(field).extend(ids));
            }))
        });
        let clear = (!chosen.is_empty()).then(|| {
            text_button("filter-clear", tr(field.clear()).to_owned(), cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.change_filter(cx, |filter| filter.of_mut(field).clear());
                },
            ))
        });
        let back = (palette.choices.fields().len() > 1).then(|| {
            text_button("filter-back", tr("Back").to_owned(), cx)
                .on_click(cx.listener(|this, _, window, cx| this.enter_field(None, window, cx)))
        });
        let none = matching
            .is_empty()
            .then(|| div().px_2().py_2().opacity(0.6).child(tr(field.none())));
        Some(
            body.children(rows)
                .children(none)
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .px_2()
                        .pt_1()
                        .text_xs()
                        .children(back)
                        .children(all)
                        .children(clear),
                )
                .into_any_element(),
        )
    }
}

/// How many choices are shown at once.
const ROWS: usize = 10;

fn text_button(id: impl Into<ElementId>, label: String, cx: &Context<Workbench>) -> Stateful<Div> {
    let id = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector)
        .px_2()
        .py_0p5()
        .rounded_md()
        .cursor_pointer()
        .hover(|button| button.bg(cx.theme().accent))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::{Choice, Choices, Field, Filter, Scope};

    fn scope(host: &str, project: Option<&str>) -> Scope {
        Scope {
            host: host.to_owned(),
            project: project.map(str::to_owned),
        }
    }

    #[test]
    fn what_is_chosen_of_both_fields_must_hold() {
        let mut filter = Filter::default();
        assert!(filter.keeps(Some(&scope("", None))));
        filter.toggle(Field::Host, "box");
        assert!(filter.keeps(None));
        assert!(!filter.keeps(Some(&scope("", Some("/a")))));
        assert!(filter.keeps(Some(&scope("box", None))));
        filter.toggle(Field::Project, "/a");
        assert!(!filter.keeps(Some(&scope("box", None))));
        assert!(filter.keeps(Some(&scope("box", Some("/a")))));
        assert_eq!(filter.count(), 2);
        filter.toggle(Field::Host, "box");
        assert!(filter.keeps(Some(&scope("", Some("/a")))));
    }

    #[test]
    fn one_of_a_kind_is_not_offered() {
        let choice = |id: &str| Choice {
            id: id.to_owned(),
            label: id.to_uppercase(),
            detail: format!("/src/{id}"),
            count: 1,
        };
        let choices = Choices {
            hosts: vec![choice("local")],
            projects: vec![choice("web"), choice("api")],
        };
        assert_eq!(choices.fields(), [Field::Project]);
        let found = choices.matching(Field::Project, " src/AP");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "api");
    }
}

#[cfg(test)]
mod window_tests {
    use std::path::PathBuf;

    use gpui_kit::{Entity, TestAppContext, VisualTestContext};

    use super::super::tests::workbench;
    use super::Workbench;
    use crate::remotes::Remote;

    fn listed(view: &Entity<Workbench>, cx: &mut VisualTestContext) -> (Vec<String>, usize) {
        view.update(cx, |workbench, _| {
            let narrowed = workbench.palette.as_ref().map_or(0, |p| p.filter.count());
            (workbench.palette_titles(), narrowed)
        })
    }

    fn keys(keys: &str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn the_filter_is_chosen_with_the_keys_and_taken_away_again(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |workbench, _| {
                workbench.remotes = ["web", "api"]
                    .map(|name| Remote {
                        host: "box".to_owned(),
                        repository: PathBuf::from(format!("/srv/{name}")),
                        forward: Vec::new(),
                    })
                    .into();
            });
        });
        keys("ctrl-k", cx);
        // This computer and a host, and two projects: the fields come first.
        keys("tab", cx);
        keys("enter", cx);
        // The second host is the one on the network.
        keys("down", cx);
        keys("enter", cx);
        assert_eq!(listed(&view, cx).1, 1);
        // Escape goes back to the fields, and then to the list, which stays narrowed.
        keys("escape", cx);
        keys("escape", cx);
        assert!(view.update(cx, |w, _| {
            w.palette.as_ref().is_some_and(|p| p.menu.is_none())
        }));
        assert_eq!(listed(&view, cx).1, 1);
        let all = cx.debug_bounds("palette-clear").expect("a way to clear");
        cx.simulate_click(all.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(listed(&view, cx).1, 0);
        // The filter does not outlast the list.
        keys("escape", cx);
        keys("ctrl-k", cx);
        assert_eq!(listed(&view, cx).1, 0);
    }
}
