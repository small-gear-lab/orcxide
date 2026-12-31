//! How the Threads section of the sidebar looks.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7:
//! `src/renderer/src/components/sidebar/threads/ThreadCard.tsx`, `ThreadList.tsx`, `ThreadRow.tsx`, `ThreadMenu.tsx`,
//! `ThreadDisplayMenu.tsx`, `ThreadDestinationPicker.tsx`, `src/renderer/src/components/sidebar/SidebarBotsSplit.tsx`
//! and `src/shared/settings/thread-row-display.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use serde::{Deserialize, Serialize};

use super::{Row, Snooze, Workbench};
use crate::i18n::{tr, trf};
use crate::status::Status;
use crate::workbench::bot_cards::agent_name;
use crate::workbench::bot_items::{Picking, Snoozed};
use crate::workbench::children::Terminal;
use crate::workbench::project_icon::mark;
use crate::workbench::sections::Section;
use crate::workbench::sidebar::{badge, small};
use crate::workbench::sidebar_menu::entry;
use crate::workbench::view::Dragging;

/// Orca's lowest height of the section that can be dragged to.
const LOWEST: f32 = 136.;
/// What is left of the sidebar above the section.
const ABOVE: f32 = 120.;

/// The edge above the section, while it is dragged.
#[derive(Debug, Clone, Copy)]
pub(in super::super) struct ThreadsEdge;

/// A part of a row that can be left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum Part {
    ProjectBadge,
    WorkspaceName,
    ProjectName,
    AgentIcon,
    Timestamp,
    Status,
}

/// The parts of a row that are shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in super::super) struct Display(BTreeSet<Part>);

impl Default for Display {
    fn default() -> Self {
        Self(BTreeSet::from([
            Part::ProjectBadge,
            Part::WorkspaceName,
            Part::Timestamp,
            Part::Status,
        ]))
    }
}

impl Display {
    fn shows(&self, part: Part) -> bool {
        self.0.contains(&part)
    }

    fn toggle(&mut self, part: Part) {
        if !self.0.remove(&part) {
            self.0.insert(part);
        }
    }
}

/// The parts as the menu names them.
const PARTS: [(&str, Part); 6] = [
    ("Project badge", Part::ProjectBadge),
    ("Workspace name", Part::WorkspaceName),
    ("Project name", Part::ProjectName),
    ("Agent icon", Part::AgentIcon),
    ("Last activity time", Part::Timestamp),
    ("Status indicator", Part::Status),
];

/// How long ago `at` was, as short as Orca says it; both in milliseconds.
pub(super) fn ago(at: u64, now: u64) -> String {
    crate::dashboard::ago(at / 1000, now / 1000).map_or_else(
        || tr("now").to_owned(),
        |(count, unit)| format!("{count}{unit}"),
    )
}

/// What a row says of its agent.
fn said(row: &Row, monitoring: bool) -> &'static str {
    match row.status {
        _ if monitoring && row.pane.is_some() => tr("Monitoring background tasks"),
        _ if row.pane.is_none() => tr("Closed"),
        None => tr("Open"),
        Some(Status::Done) if row.unread => tr("Agent finished · Unread"),
        Some(Status::Done) => tr("Agent finished"),
        Some(Status::Working) => tr("Working"),
        Some(Status::Waiting) => tr("Waiting for input"),
        Some(Status::Failed) => tr("Failed"),
        Some(Status::Running) => tr("Idle"),
    }
}

/// When a snoozed thread is back, so that it does not read as an age; in Orca's words.
pub(super) fn wakes_in(until: u64, now: u64) -> String {
    if until <= now {
        return tr("now").to_owned();
    }
    let minutes = (until / 60_000).saturating_sub(now / 60_000).max(1);
    if minutes < 60 {
        trf("in {}m", &[&minutes.to_string()])
    } else if minutes < 24 * 60 {
        trf("in {}h", &[&minutes.div_ceil(60).to_string()])
    } else {
        trf("in {}d", &[&minutes.div_ceil(24 * 60).to_string()])
    }
}

/// The choices of a snooze with when each ends, the soonest first, in milliseconds since 1970.
fn snooze_choices(now: DateTime, zone: &TimeZone) -> Vec<(String, u64)> {
    let millis = |at: DateTime| {
        let at = zone.to_timestamp(at).ok()?.as_millisecond();
        u64::try_from(at).ok()
    };
    let morning = |days: i64| {
        let day = now.date().saturating_add(days.days());
        millis(day.at(9, 0, 0, 0))
    };
    let after = |minutes: i64| millis(now.saturating_add(minutes.minutes()));
    // On a Sunday, Monday is tomorrow.
    let monday = 7 - i64::from(now.weekday().to_monday_zero_offset());
    let mut choices = vec![
        (tr("15 minutes").to_owned(), after(15)),
        (tr("1 hour").to_owned(), after(60)),
        (trf("{} hours", &["3"]), after(180)),
        (tr("Tomorrow").to_owned(), morning(1)),
    ];
    if monday > 1 {
        choices.push((tr("Next week").to_owned(), morning(monday)));
    }
    choices
        .into_iter()
        .filter_map(|(label, until)| Some((label, until?)))
        .collect()
}

/// What a row says when the pointer rests on it.
fn tip_of(row: &Row, monitoring: bool, place: &Place, agent: &str) -> String {
    let state = said(row, monitoring);
    [
        row.title.clone(),
        place.location(),
        format!("{agent} \u{b7} {state}"),
    ]
    .into_iter()
    .filter(|line| !line.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

fn thread_menu(
    menu: PopupMenu,
    workbench: &WeakEntity<Workbench>,
    key: &str,
    (done, snoozed): (bool, bool),
    waiting: &[(String, Terminal)],
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (toggled, deleted, woken) = (key.to_owned(), key.to_owned(), key.to_owned());
    let label = if done {
        "Reopen thread"
    } else {
        "Move to Done"
    };
    let menu = open_workers(menu, workbench, waiting);
    let menu = menu.item(entry(workbench, label, move |this, _, cx| {
        this.set_thread_done(&toggled, !done, cx);
    }));
    let menu = if snoozed {
        menu.item(entry(workbench, "Wake thread", move |this, _, cx| {
            this.snooze_thread(&woken, None, cx);
        }))
    } else {
        let (workbench, key) = (workbench.clone(), key.to_owned());
        menu.submenu(tr("Snooze"), window, cx, move |mut menu, _, _| {
            let zone = TimeZone::system();
            let now = zone.to_datetime(Timestamp::now());
            for (label, until) in snooze_choices(now, &zone) {
                let (workbench, key) = (workbench.clone(), key.clone());
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.snooze_thread(&key, Some(until), cx);
                    });
                }));
            }
            let key = key.clone();
            menu.separator().item(entry(
                &workbench,
                "Pick a time…",
                move |this, window, cx| this.pick_thread_time(&key, window, cx),
            ))
        })
    };
    menu.separator().item(entry(
        workbench,
        "Delete thread",
        move |this, window, cx| {
            this.ask_thread_deletion(&deleted, window, cx);
        },
    ))
}

/// "Open worker · …" for each worker of the thread that waits, as `UnifiedThreadMenu.tsx` of Orca
/// (<https://github.com/stablyai/orca>), commit e00f8a7b6, offers them. Copyright (c) 2026 Lovecast Inc., MIT License:
/// see `licenses/orca-MIT.txt`.
fn open_workers(
    mut menu: PopupMenu,
    workbench: &WeakEntity<Workbench>,
    waiting: &[(String, Terminal)],
) -> PopupMenu {
    for (name, terminal) in waiting {
        let (workbench, terminal) = (workbench.clone(), terminal.clone());
        let label = trf("Open worker · {}", &[name]);
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let _ = workbench.update(cx, |this, cx| {
                this.go_to_worker(&terminal, window, cx);
            });
        }));
    }
    menu
}

/// Where a thread is, as a row says it.
struct Place {
    /// The number and the name of its project.
    project: Option<(usize, String)>,
    /// The name of its workspace.
    workspace: String,
    home: bool,
}

impl Place {
    fn location(&self) -> String {
        let project = self.project.as_ref().map(|(_, name)| name.as_str());
        let workspace = Some(self.workspace.as_str()).filter(|name| Some(*name) != project);
        [project, workspace]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    }

    fn subtitle(&self, display: &Display) -> String {
        let project = self.project.as_ref().map(|(_, name)| name.as_str());
        let workspaces = display.shows(Part::WorkspaceName);
        let show_project =
            display.shows(Part::ProjectName) || (workspaces && self.workspace.is_empty());
        let project = project.filter(|_| show_project);
        let workspace = Some(self.workspace.as_str()).filter(|name| {
            workspaces
                && !self.home
                && !name.is_empty()
                && (!show_project || Some(*name) != project)
        });
        [project, workspace]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    }
}

impl Workbench {
    fn thread_place(&self, path: &Path) -> Place {
        let projects = self.sidebar.projects.iter().enumerate();
        let project = projects
            .filter(|(_, p)| p.worktrees.iter().any(|w| w.path == path))
            .map(|(number, p)| (number, p.repository.name.clone()))
            .next();
        let home = self.kept.threads.home.as_deref() == Some(path);
        let workspace = if home {
            tr("Home").to_owned()
        } else {
            self.workspace_name(path)
        };
        Place {
            project,
            workspace,
            home,
        }
    }

    /// The section; `alone` when it is all that is listed below the bots.
    pub(in super::super) fn threads_section(&self, alone: bool, cx: &Context<Self>) -> Option<Div> {
        if !self.sections().threads {
            return None;
        }
        let folded = !alone && self.kept.view.threads_folded;
        let height = self.kept.view.threads_height;
        let section = div()
            .relative()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(cx.theme().border)
            .map(|section| {
                if folded {
                    section.flex_none()
                } else if alone {
                    section.flex_1().min_h_0()
                } else if height > 0 {
                    section.flex_none().h(px(f32::from(height)))
                } else {
                    section.flex_none().max_h(relative(0.35))
                }
            })
            .child(Self::threads_heading(alone, folded, cx))
            .when(!folded, |section| section.child(self.thread_rows(cx)))
            .when(!folded && !alone, |section| {
                section.child(Self::threads_edge(cx))
            });
        Some(section)
    }

    fn threads_edge(cx: &Context<Self>) -> impl IntoElement + use<> {
        let lit = cx.theme().drag_border;
        div()
            .id("threads-resize")
            .debug_selector(|| "threads-resize".to_owned())
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(4.))
            .cursor_row_resize()
            .occlude()
            .hover(move |edge| edge.bg(lit))
            .tooltip(|window, cx| Tooltip::new(tr("Resize threads")).build(window, cx))
            .on_drag(ThreadsEdge, |_, _, _, cx| cx.new(|_| Dragging))
            .on_click(cx.listener(|this, click: &ClickEvent, _, cx| {
                if click.click_count() == 2 {
                    this.arrange_window(|view| view.threads_height = 0, cx);
                }
            }))
    }

    pub(in super::super) fn drag_threads_height(
        &mut self,
        event: &DragMoveEvent<ThreadsEdge>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tallest = f32::from(event.bounds.size.height) - ABOVE;
        let height = f32::from(event.bounds.bottom() - event.event.position.y);
        let height = height.clamp(LOWEST, tallest.max(LOWEST)).round();
        let height = format!("{height}").parse().unwrap_or(0);
        self.arrange_window(|view| view.threads_height = height, cx);
    }

    fn threads_heading(alone: bool, folded: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let tip = |id: &'static str, icon: IconName, said: &'static str| {
            small(id, icon)
                .debug_selector(move || id.to_owned())
                .tooltip(move |window, cx| Tooltip::new(tr(said)).build(window, cx))
        };
        let fold = (!alone).then(|| {
            let (icon, said) = if folded {
                (IconName::ChevronRight, "Expand threads")
            } else {
                (IconName::ChevronDown, "Collapse threads")
            };
            tip("threads-fold", icon, said)
                .on_click(cx.listener(|this, _, _, cx| this.fold_threads(cx)))
        });
        div()
            .id("threads-heading")
            .debug_selector(|| "threads-heading".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Threads")),
            )
            .children(fold)
            .child(
                tip("new-thread", IconName::SquarePen, "New thread")
                    .on_click(cx.listener(|this, _, window, cx| this.new_thread(None, window, cx))),
            )
            .child(
                tip("new-thread-in", IconName::ChevronsUpDown, "New thread in…")
                    .on_click(cx.listener(|this, _, window, cx| this.ask_thread_place(window, cx))),
            )
            .child(Self::thread_display_button(cx))
            .context_menu(move |menu, window, cx| {
                Self::heading_menu(&workbench, Section::Threads, menu, window, cx)
            })
    }

    /// The parts of a row as items of a menu.
    pub(in super::super) fn part_items(
        workbench: &WeakEntity<Self>,
        display: &Display,
        mut menu: PopupMenu,
    ) -> PopupMenu {
        for (label, part) in PARTS {
            let of = workbench.clone();
            let item = PopupMenuItem::new(tr(label)).checked(display.shows(part));
            menu = menu.item(item.on_click(move |_, _, cx| {
                let _ = of.update(cx, |this, cx| {
                    this.arrange_window(|view| view.thread_display.toggle(part), cx);
                });
            }));
        }
        menu
    }

    fn thread_display_button(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let button = Button::new("thread-display")
            .ghost()
            .xsmall()
            .icon(IconName::ListFilter)
            .tooltip(tr("Thread display"))
            .dropdown_menu(move |mut menu, _, cx| {
                let Some(this) = workbench.upgrade() else {
                    return menu;
                };
                let display = this.read(cx).kept.view.thread_display.clone();
                menu = menu.label(tr("Thread display"));
                Self::part_items(&workbench, &display, menu)
            });
        div()
            .debug_selector(|| "thread-display".to_owned())
            .child(button)
    }

    fn thread_rows(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let done = &self.kept.threads.done;
        let shown = self.kept.threads.done_shown && !done.is_empty();
        let header = div()
            .id("threads-done")
            .debug_selector(|| "threads-done".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_3()
            .h_7()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(tr("Done"))
            .child(done.len().to_string())
            .child(div().flex_1())
            .when(!done.is_empty(), |header| {
                let icon = if shown {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                header
                    .cursor_pointer()
                    .child(Icon::new(icon).size_3p5())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.kept.threads.done_shown = !this.kept.threads.done_shown;
                        cx.notify();
                    }))
            });
        let snoozed = &self.kept.threads.snoozed;
        let snoozed_shown = self.kept.threads.snoozed_shown;
        let snoozed_header = (!snoozed.is_empty()).then(|| {
            let icon = if snoozed_shown {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            div()
                .id("threads-snoozed")
                .debug_selector(|| "threads-snoozed".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .px_3()
                .h_7()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .cursor_pointer()
                .child(tr("Snoozed"))
                .child(snoozed.len().to_string())
                .child(div().flex_1())
                .child(Icon::new(icon).size_3p5())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.kept.threads.snoozed_shown = !this.kept.threads.snoozed_shown;
                    cx.notify();
                }))
        });
        let snoozed: Vec<_> = snoozed
            .iter()
            .enumerate()
            .filter(|_| snoozed_shown)
            // Numbered after the others, so that no two rows share an id.
            .map(|(number, row)| {
                let number = number + self.kept.threads.open.len() + done.len();
                self.thread_row(number, row, cx)
            })
            .collect();
        let rows = self.kept.threads.open.iter().enumerate();
        div()
            .id("threads-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .pl_1()
            .overflow_y_scroll()
            .children(rows.map(|(number, row)| self.thread_row(number, row, cx)))
            .children(snoozed_header)
            .children(snoozed)
            .child(header)
            .when(shown, |list| {
                let rows = done.iter().enumerate();
                list.children(rows.map(|(number, row)| self.thread_row(number, row, cx)))
            })
    }

    pub(in super::super) fn thread_row(
        &self,
        number: usize,
        row: &Row,
        cx: &Context<Self>,
    ) -> AnyElement {
        let display = &self.kept.view.thread_display;
        let place = self.thread_place(&row.workspace);
        let name = if row.done {
            "thread-done-row"
        } else {
            "thread"
        };
        let group = SharedString::from(format!("{name}-{number}"));
        let selected = row.pane.is_some()
            && self.overlay.is_none()
            && self.workspace().path.as_ref() == Some(&row.workspace)
            && self.active_pane() == row.pane;
        let project = place
            .project
            .as_ref()
            .filter(|_| display.shows(Part::ProjectBadge));
        let agent = agent_name(row.agent.split(':').next().unwrap_or_default()).to_owned();
        let file = row.pane.and_then(|pane| self.panes.get(&pane));
        let file = file.and_then(|pane| pane.status_file.as_deref());
        let monitoring = row
            .status
            .is_some_and(|status| crate::monitoring::while_working(status, file).is_some());
        let tip = tip_of(row, monitoring, &place, &agent);
        let subtitle = place.subtitle(display);
        let review = (self.unified() && !self.kept.view.unified.hide_reviews)
            .then(|| self.thread_review(name, number, &row.workspace))
            .flatten();
        let key = row.key.clone();
        let element = div()
            .id((name, number))
            .debug_selector(move || format!("{name}-{number}"))
            .group(group.clone())
            .flex()
            .flex_none()
            .items_start()
            .gap_1p5()
            .py_1p5()
            .pl_3()
            .pr_2()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |row| row.bg(cx.theme().sidebar_accent))
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .children(project.and_then(|(number, _)| self.badge_of_project(*number)))
            .children(display.shows(Part::AgentIcon).then(|| {
                // One that the user gave a picture shows it.
                crate::custom_agents::icon_of(&self.agents, &row.agent).map_or_else(
                    || badge(&agent).into_any_element(),
                    |url| crate::workbench::web_picture::agent_icon(url).into_any_element(),
                )
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(self.thread_title(number, row, group, selected, cx))
                    .children((!subtitle.is_empty() || review.is_some()).then(|| {
                        div()
                            .flex()
                            .gap_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(div().flex_1().truncate().child(subtitle))
                            .children(review)
                    })),
            )
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_agent_thread(&key, window, cx)),
            );
        self.with_thread_menu(element, row, cx)
    }

    /// The row with its menu, and the times to snooze it until while they are picked.
    fn with_thread_menu(
        &self,
        element: Stateful<Div>,
        row: &Row,
        cx: &Context<Self>,
    ) -> AnyElement {
        let waiting = row
            .pane
            .map_or_else(Vec::new, |pane| self.waiting_workers(pane));
        let workbench = cx.weak_entity();
        if !row.kept {
            if waiting.is_empty() {
                return element.into_any_element();
            }
            return element
                .context_menu(move |menu, _, _| open_workers(menu, &workbench, &waiting))
                .into_any_element();
        }
        let (key, state) = (
            row.key.clone(),
            (row.done, matches!(row.snooze, Snooze::Until(_))),
        );
        let element = element.context_menu(move |menu, window, cx| {
            thread_menu(menu, &workbench, &key, state, &waiting, window, cx)
        });
        match &self.kept.threads.picking {
            Some((picked, picking)) if *picked == row.key => div()
                .flex()
                .flex_col()
                .flex_none()
                .child(element)
                .child(div().px_3().child(Self::time_picker(
                    &Snoozed::Thread(picked.clone()),
                    picking,
                    cx,
                )))
                .into_any_element(),
            _ => element.into_any_element(),
        }
    }

    fn badge_of_project(&self, number: usize) -> Option<Div> {
        let repository = &self.sidebar.projects.get(number)?.repository;
        Some(mark(
            number,
            &repository.name,
            repository.settings.icon.as_ref(),
            repository.settings.color.as_deref(),
        ))
    }

    /// The first line of a row: the title, what moves it, when something last happened, and how it stands.
    fn thread_title(
        &self,
        number: usize,
        row: &Row,
        group: SharedString,
        selected: bool,
        cx: &Context<Self>,
    ) -> Div {
        let display = &self.kept.view.thread_display;
        let dot = match row.status {
            _ if row.pane.is_none() => None,
            None | Some(Status::Running) => None,
            Some(Status::Done) => row
                .unread
                .then(|| div().size_2().rounded_full().bg(cx.theme().primary)),
            Some(status) => {
                let file = row.pane.and_then(|pane| self.panes.get(&pane));
                let file = file.and_then(|pane| pane.status_file.as_deref());
                Some(div().child(crate::look::work_mark(status, file, cx)))
            }
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(row.unread, |title| title.font_weight(FontWeight::MEDIUM))
                    .when(!row.unread && !selected, |title| title.opacity(0.7))
                    .child(row.title.clone()),
            )
            .children(
                row.kept
                    .then(|| Self::thread_toggle(number, row, group, cx)),
            )
            .children(display.shows(Part::Timestamp).then(|| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(row.ago.clone())
            }))
            // The empty slot keeps the times aligned.
            .children(display.shows(Part::Status).then(|| {
                div()
                    .flex()
                    .flex_none()
                    .w_3()
                    .justify_center()
                    .children(dot)
            }))
    }

    /// The button of a row that moves it to Done or back, shown while the pointer is over it.
    fn thread_toggle(
        number: usize,
        row: &Row,
        group: SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let done = row.done;
        let (icon, said, name) = if done {
            (IconName::RotateCcw, "Reopen thread", "thread-reopen")
        } else {
            (IconName::Check, "Move to Done", "thread-to-done")
        };
        let key = row.key.clone();
        let label = format!("{}: {}", tr(said), row.title);
        small((name, number), icon)
            .debug_selector(move || format!("{name}-{number}"))
            .invisible()
            .group_hover(group, Styled::visible)
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_thread_done(&key, !done, cx);
            }))
    }

    pub(in super::super) fn ask_thread_place(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette = None;
        self.open_palette(crate::workbench::palette::Kind::ThreadPlace, window, cx);
    }

    /// The workspaces a new thread can be started in: the one that is shown first, then by when something last
    /// happened in them.
    pub(in super::super) fn thread_places(&self) -> Vec<(String, Option<PathBuf>)> {
        let current = self.workspace().path.as_ref();
        let stirred = |path: &Path| {
            let found = self
                .workspaces
                .iter()
                .find(|w| w.path.as_deref() == Some(path));
            found.and_then(|w| w.stirred).unwrap_or(0)
        };
        let mut places: Vec<(bool, u64, String, PathBuf)> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| {
                project.worktrees.iter().filter(|w| !w.bare).map(move |w| {
                    let name = self.workspace_name(&w.path);
                    let title = if name == project.repository.name {
                        name
                    } else {
                        format!("{} / {name}", project.repository.name)
                    };
                    (
                        current == Some(&w.path),
                        stirred(&w.path),
                        title,
                        w.path.clone(),
                    )
                })
            })
            .filter(|(.., path)| !self.threadless(path))
            .collect();
        places
            .sort_by_key(|(current, at, ..)| (std::cmp::Reverse(*current), std::cmp::Reverse(*at)));
        let home = (tr("Home").to_owned(), None);
        std::iter::once(home)
            .chain(places.into_iter().map(|(current, _, title, path)| {
                let title = if current {
                    format!("{title} \u{b7} {}", tr("Current"))
                } else {
                    title
                };
                (title, Some(path))
            }))
            .collect()
    }
}

impl Workbench {
    /// Show a calendar and a time under the row of a thread, to snooze it until then.
    fn pick_thread_time(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let picking = Picking::new(window, cx);
        self.kept.threads.picking = Some((key.to_owned(), picking));
        cx.notify();
    }
}

#[cfg(test)]
mod snooze_tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::{snooze_choices, wakes_in};

    #[test]
    fn the_choices_are_orcas_and_the_wake_reads_ahead() {
        let choices = |day| {
            let now = date(2026, 12, day).at(10, 0, 0, 0);
            snooze_choices(now, &TimeZone::UTC).len()
        };
        // A Wednesday offers next week too; on a Sunday that is tomorrow.
        assert_eq!((choices(30), choices(27)), (5, 4));
        assert_eq!(wakes_in(3 * 60_000, 0), "in 3m");
        assert_eq!(wakes_in(150 * 60_000, 0), "in 3h");
        assert_eq!(wakes_in(25 * 3_600_000, 0), "in 2d");
        assert_eq!(wakes_in(0, 1), "now");
    }
}
