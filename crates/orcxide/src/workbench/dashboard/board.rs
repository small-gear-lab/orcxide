// The board of the dashboard, its toolbar, its cards, its settings, the dialog of a card and their words follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/dashboard/board/AgentKanbanBoard.tsx
//   src/renderer/src/components/dashboard/board/AgentKanbanCard.tsx
//   src/renderer/src/components/dashboard/board/AgentCardLastMessages.tsx
//   src/renderer/src/components/dashboard/board/AgentDashboardToolbar.tsx
//   src/renderer/src/components/dashboard/settings/AgentDashboardSettingsMenu.tsx
//   src/renderer/src/components/dashboard/terminal-preview/AgentTerminalDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The board: a column for each state, a card for each agent, and a look into its terminal.

use std::collections::BTreeSet;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::Workbench;
use super::super::dialog::button;
use super::Key;
use crate::config::{DashboardConfig, DashboardMode};
use crate::dashboard::{Bucket, Card, Filters, Review, ago, lane, toggle};
use crate::i18n::{tr, trf};
use crate::status::Status;
use crate::terminal_view::{SendBackTab, SendTab, TerminalView};

const CONTEXT: &str = "AgentBoard";
/// Added in the window of its own.
const OWN_WINDOW: &str = "AgentBoardWindow";
/// The key context of the preview of a terminal, which takes Escape.
const PREVIEW: &str = "AgentPreview";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
pub mod keys {
    gpui_kit::actions!(
        dashboard,
        [ToggleDashboard, DismissBoard, FindAgent, CloseBoardWindow]
    );
}
use keys::{CloseBoardWindow, DismissBoard, FindAgent};

/// The keys of the board, which are not to be changed.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", DismissBoard, Some(CONTEXT)),
        KeyBinding::new("escape", DismissBoard, Some(super::OPEN_CONTEXT)),
        // The agent is interrupted with it.
        KeyBinding::new("escape", NoAction {}, Some(PREVIEW)),
        KeyBinding::new("ctrl-k", FindAgent, Some(CONTEXT)),
        KeyBinding::new("ctrl-w", CloseBoardWindow, Some(OWN_WINDOW)),
    ]);
}

/// The mark of a column.
pub(super) fn dot(bucket: Bucket, cx: &App) -> Div {
    let color = match bucket {
        Bucket::Attention => cx.theme().danger,
        Bucket::Working => cx.theme().warning,
        Bucket::Done => cx.theme().success,
        Bucket::Idle => cx.theme().muted_foreground,
    };
    div().size_1p5().flex_none().rounded_full().bg(color)
}

/// What a press in the settings of the board changes.
#[derive(Clone, Copy)]
enum Change {
    Mode(DashboardMode),
    ShowIdle,
}

/// What is chosen in the list of filters.
#[derive(Clone)]
enum Choice {
    Project(String),
    Stage(String),
    Review(Review),
}

/// A list that hangs from the top of the board.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Filter,
    Settings,
}

pub struct AgentBoard {
    workbench: WeakEntity<Workbench>,
    /// The window of the workbench.
    main: AnyWindowHandle,
    /// Whether this is a window of its own.
    popout: bool,
    focus: FocusHandle,
    preview: FocusHandle,
    search: Entity<InputState>,
    filters: Filters,
    menu: Option<Menu>,
    /// The cards whose subagents are listed.
    unfolded: Vec<Key>,
    /// The card whose terminal is shown, as it was when it was last there.
    opened: Option<Card<Key>>,
    _events: Vec<Subscription>,
    _tick: Task<()>,
}

impl Focusable for AgentBoard {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AgentBoard {
    pub(super) fn new(
        workbench: WeakEntity<Workbench>,
        main: AnyWindowHandle,
        popout: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("Search worktree, project, or agent…"))
        });
        let mut events = vec![cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())];
        if let Some(of) = workbench.upgrade() {
            // Not while the workbench itself is being made or drawn.
            events.push(cx.observe(&of, |_, _, cx| cx.notify()));
            if popout {
                // Its window goes with that of the workbench, so that it is not left alone.
                events.push(cx.observe_release_in(&of, window, |_, _, window, _| {
                    window.remove_window();
                }));
            }
        }
        // The screen in the dialog and the ages move on by themselves.
        let tick = cx.spawn(async move |this, cx| {
            for second in 1_u32.. {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.opened.is_some() || second.is_multiple_of(30) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let focus = cx.focus_handle();
        if popout {
            focus.focus(window, cx);
        }
        Self {
            workbench,
            main,
            popout,
            focus,
            preview: cx.focus_handle(),
            search,
            filters: Filters::default(),
            menu: None,
            unfolded: Vec::new(),
            opened: None,
            _events: events,
            _tick: tick,
        }
    }

    /// Do `what` with the workbench, in its window.
    fn on_workbench(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        what: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
    ) {
        let workbench = self.workbench.clone();
        let main = self.main;
        if !self.popout {
            let _ = workbench.update(cx, |this, cx| what(this, window, cx));
            return;
        }
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| {
                let _ = workbench.update(cx, |this, cx| what(this, window, cx));
            });
        });
    }

    /// Go to the agent of the card, in the window of the workbench.
    fn reveal(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = None;
        let popout = self.popout;
        self.on_workbench(window, cx, move |workbench, window, cx| {
            if popout {
                window.activate_window();
            }
            workbench.reveal_agent(key, window, cx);
        });
        cx.notify();
    }

    fn open_card(&mut self, card: Card<Key>, window: &mut Window, cx: &mut Context<Self>) {
        // A worker without a tab has no screen to look at.
        if matches!(card.key, Key::Worker(_)) {
            self.reveal(card.key, window, cx);
            return;
        }
        let key = card.key;
        self.opened = Some(card);
        self.menu = None;
        // Only a press into the terminal hands the agent the keys; until then Escape closes the dialog.
        self.focus.focus(window, cx);
        self.on_workbench(window, cx, move |workbench, _, cx| {
            workbench.ack_agent(key, cx);
        });
        cx.notify();
    }

    fn close_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opened = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened.is_some() {
            self.close_card(window, cx);
        } else if self.menu.take().is_some() {
            cx.notify();
        } else if !self.popout {
            self.on_workbench(window, cx, Workbench::close_dashboard);
        }
    }

    fn change(&self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        self.on_workbench(window, cx, move |workbench, window, cx| match change {
            Change::ShowIdle => workbench.change_setting("dashboard.show_idle", None, window, cx),
            Change::Mode(mode) => {
                let name = match mode {
                    DashboardMode::InWindow => "in-window",
                    DashboardMode::Popout => "popout",
                };
                workbench.change_setting("dashboard.mode", Some(name), window, cx);
                if mode == DashboardMode::Popout {
                    workbench.pop_out_dashboard(window, cx);
                }
            }
        });
        cx.notify();
    }

    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        match choice {
            Choice::Project(name) => toggle(&mut self.filters.projects, name),
            Choice::Stage(stage) => toggle(&mut self.filters.stages, stage),
            Choice::Review(review) => toggle(&mut self.filters.reviews, review),
        }
        cx.notify();
    }

    fn header(&self, total: usize, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Agents")))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(trf("{} total", &[&total.to_string()])),
            )
            .when(!self.popout, |row| {
                row.child(
                    div()
                        .text_xs()
                        .px_1p5()
                        .rounded_md()
                        .bg(cx.theme().muted)
                        .text_color(muted)
                        .child(tr("Over your workspace")),
                )
            })
            .child(div().flex_1())
            .when(!self.popout, |row| {
                row.child(div().text_xs().text_color(muted).child(tr("Esc Close")))
            })
            .child(
                button("board-settings", tr("Board settings"), false, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.menu = (this.menu != Some(Menu::Settings)).then_some(Menu::Settings);
                        cx.notify();
                    },
                )),
            )
            .when(!self.popout, |row| {
                row.child(
                    super::super::sidebar::small("board-close", IconName::X).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.on_workbench(window, cx, Workbench::close_dashboard);
                        },
                    )),
                )
            })
    }

    fn toolbar(&self, shown: usize, total: usize, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let searching = !self.search.read(cx).value().is_empty();
        let active = self.filters.count();
        let filter = if active == 0 {
            tr("Filter").to_owned()
        } else {
            format!("{} ({active})", tr("Filter"))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.search).cleanable(true)),
            )
            .when(searching || active > 0, |row| {
                row.child(div().text_xs().text_color(muted).child(trf(
                    "{} of {} shown",
                    &[&shown.to_string(), &total.to_string()],
                )))
            })
            .child(
                button("board-filter", filter, false, cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.menu = (this.menu != Some(Menu::Filter)).then_some(Menu::Filter);
                        cx.notify();
                    },
                )),
            )
    }

    /// The filters that are on, each with what takes it off again.
    fn chips(&self, cx: &Context<Self>) -> Option<Div> {
        if self.filters.count() == 0 {
            return None;
        }
        let projects = self.filters.projects.iter().map(|name| {
            let said = name.clone();
            (said, Choice::Project(name.clone()))
        });
        let stages = self
            .filters
            .stages
            .iter()
            .map(|stage| (stage.clone(), Choice::Stage(stage.clone())));
        let reviews = self.filters.reviews.iter().map(|&review| {
            let said = trf("Review: {}", &[tr(review.name())]);
            (said, Choice::Review(review))
        });
        let chips = projects.chain(stages).chain(reviews).enumerate();
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .px_3()
                .py_1()
                .children(chips.map(|(at, (said, choice))| {
                    chip(("board-chip", at), format!("{said} ×"), true, cx).on_click(
                        cx.listener(move |this, _, _, cx| this.choose(choice.clone(), cx)),
                    )
                }))
                .child(
                    chip("board-clear", tr("Clear all filters").to_owned(), false, cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.filters = Filters::default();
                            cx.notify();
                        }),
                    ),
                ),
        )
    }

    fn menu_box(cx: &App) -> Div {
        div()
            .occlude()
            .absolute()
            .top(px(40.))
            .right(px(12.))
            .w(px(288.))
            .max_h(px(420.))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_xs()
    }

    fn filter_menu(&self, cards: &[Card<Key>], cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let projects: BTreeSet<&str> = cards.iter().map(|c| c.project.as_str()).collect();
        let stages: BTreeSet<&str> = cards.iter().filter_map(|c| c.stage.as_deref()).collect();
        let heading = |said: &'static str| div().pt_1().text_color(muted).child(tr(said));
        let row = |at: usize, said: String, on: bool, count: usize, choice: Choice| {
            div()
                .id(("board-filter-row", at))
                .debug_selector(move || format!("board-filter-row-{at}"))
                .flex()
                .flex_none()
                .gap_2()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().accent))
                .child(div().w_3().child(if on { "✓" } else { "" }))
                .child(div().flex_1().min_w_0().truncate().child(said))
                .child(div().text_color(muted).child(count.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(choice.clone(), cx)))
        };
        let mut at = 0;
        let mut number = || {
            at += 1;
            at - 1
        };
        let projects: Vec<_> = projects
            .into_iter()
            .map(|name| {
                row(
                    number(),
                    name.to_owned(),
                    self.filters.projects.contains(name),
                    cards.iter().filter(|c| c.project == name).count(),
                    Choice::Project(name.to_owned()),
                )
            })
            .collect();
        let stages: Vec<_> = stages
            .into_iter()
            .map(|stage| {
                row(
                    number(),
                    stage.to_owned(),
                    self.filters.stages.contains(stage),
                    cards
                        .iter()
                        .filter(|c| c.stage.as_deref() == Some(stage))
                        .count(),
                    Choice::Stage(stage.to_owned()),
                )
            })
            .collect();
        let reviews: Vec<_> = Review::ALL
            .into_iter()
            .map(|review| {
                row(
                    number(),
                    tr(review.name()).to_owned(),
                    self.filters.reviews.contains(&review),
                    cards.iter().filter(|c| c.review_state() == review).count(),
                    Choice::Review(review),
                )
            })
            .collect();
        Self::menu_box(cx)
            .id("board-filters")
            .overflow_y_scroll()
            .child(heading("Project"))
            .children(projects)
            .child(heading("Workspace status"))
            .children(stages)
            .child(heading("PR / MR status"))
            .children(reviews)
    }

    fn settings_menu(config: DashboardConfig, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let mode = |id: &'static str, said: &'static str, mode: DashboardMode| {
            chip(id, tr(said).to_owned(), config.mode == mode, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.change(Change::Mode(mode), window, cx);
                },
            ))
        };
        let idle = if config.show_idle { "On" } else { "Off" };
        Self::menu_box(cx)
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Open as")))
            .child(div().text_color(muted).child(tr(
                "Show the dashboard as an in-window board beside the sidebar or a separate pop-out window.",
            )))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(mode("board-mode-window", "In-window", DashboardMode::InWindow))
                    .child(mode("board-mode-popout", "Pop-out", DashboardMode::Popout)),
            )
            .child(
                div()
                    .pt_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Show idle agents")),
            )
            .child(div().text_color(muted).child(tr(
                "Include agents that have gone quiet for 30 minutes without reporting completion. Hidden by default.",
            )))
            .child(
                div().flex().child(
                    chip("board-show-idle", tr(idle).to_owned(), config.show_idle, cx).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.change(Change::ShowIdle, window, cx);
                        }),
                    ),
                ),
            )
    }

    fn card(&self, number: usize, card: &Card<Key>, now: u64, cx: &Context<Self>) -> Stateful<Div> {
        let (border, fill) = match card.bucket {
            Bucket::Attention => (
                cx.theme().danger.opacity(0.4),
                cx.theme().danger.opacity(0.06),
            ),
            Bucket::Done if card.unseen => (
                cx.theme().success.opacity(0.4),
                cx.theme().success.opacity(0.06),
            ),
            _ => (cx.theme().border, cx.theme().background),
        };
        let opened = card.clone();
        div()
            .id(("board-card", number))
            .debug_selector(move || format!("board-card-{number}"))
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .bg(fill)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_card(opened.clone(), window, cx);
            }))
            .child(Self::card_head(card, cx))
            .children(Self::card_said(card, cx))
            .children(card.ask.clone().map(|ask| {
                div()
                    .flex()
                    .gap_1()
                    .px_1p5()
                    .py_1()
                    .rounded_md()
                    .bg(cx.theme().danger.opacity(0.12))
                    .text_xs()
                    .child(Icon::new(IconName::CircleQuestionMark).size_3())
                    .child(div().flex_1().min_w_0().line_clamp(2).child(ask))
            }))
            .children(self.card_subagents(number, card, cx))
            .child(Self::card_foot(card, now, cx))
    }

    /// The name of what the card is about, its state, and its agent.
    fn card_head(card: &Card<Key>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let (heading, _) = card.heading();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(card.unseen, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .when(!card.unseen, |d| d.text_color(muted))
                            .child(heading.to_owned()),
                    )
                    .children(card.ask.is_none().then(|| {
                        if card.monitoring {
                            Icon::new(IconName::Activity)
                                .size_3()
                                .text_color(cx.theme().muted_foreground)
                                .into_any_element()
                        } else {
                            crate::look::status_mark(card.status, cx)
                        }
                    })),
            )
            .child(div().text_xs().text_color(muted).child(card.agent.clone()))
    }

    /// The last that was asked and answered, or what the agent is on.
    fn card_said(card: &Card<Key>, cx: &Context<Self>) -> Vec<Div> {
        let line = |who: &str, text: &str, lines: usize| {
            div()
                .line_clamp(lines)
                .text_xs()
                .child(format!("{who} {text}"))
        };
        let asked = card
            .asked
            .as_deref()
            .map(|text| line(tr("You"), text, 1).text_color(cx.theme().muted_foreground));
        let answered = card
            .answered
            .as_deref()
            .map(|text| line(&card.agent, text, 2));
        let said = card.asked.is_some() || card.answered.is_some();
        let task = card
            .task
            .clone()
            .filter(|_| !said)
            .map(|task| div().line_clamp(2).text_xs().child(task));
        let failed = (card.status == Status::Failed).then(|| {
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(tr("Failed"))
        });
        [asked, answered, task, failed]
            .into_iter()
            .flatten()
            .collect()
    }

    fn card_subagents(&self, number: usize, card: &Card<Key>, cx: &Context<Self>) -> Option<Div> {
        let count = card.subagents.len();
        if count == 0 {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let key = card.key;
        let unfolded = self.unfolded.contains(&key);
        let said = if count == 1 {
            tr("1 subagent").to_owned()
        } else {
            trf("{} subagents", &[&count.to_string()])
        };
        let mark = if unfolded { "⌄" } else { "›" };
        let head = div()
            .id(("board-subagents", number))
            .debug_selector(move || format!("board-subagents-{number}"))
            .text_xs()
            .text_color(muted)
            .child(format!("{said} {mark}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if let Some(at) = this.unfolded.iter().position(|&k| k == key) {
                    this.unfolded.remove(at);
                } else {
                    this.unfolded.push(key);
                }
                cx.notify();
            }));
        let names = unfolded.then(|| {
            div()
                .ml_1()
                .pl_2()
                .border_l_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(muted)
                .children(card.subagents.iter().map(|name| div().child(name.clone())))
        });
        Some(div().flex().flex_col().gap_1().child(head).children(names))
    }

    /// Where the agent is, and since when.
    fn card_foot(card: &Card<Key>, now: u64, cx: &Context<Self>) -> Div {
        let (_, names_workspace) = card.heading();
        let age = (card.since() > 0).then(|| age_said(card.since(), now));
        div()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(card.project.clone()))
            .children(
                names_workspace.then(|| div().min_w_0().truncate().child(card.workspace.clone())),
            )
            .children(
                card.review
                    .map(|(number, state)| div().child(format!("#{number} {}", tr(state.name())))),
            )
            .child(div().flex_1())
            .children(age.map(|age| div().flex_none().child(age)))
    }

    fn column(
        &self,
        bucket: Bucket,
        cards: &[Card<Key>],
        first: usize,
        now: u64,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let rows: Vec<_> = lane(cards, bucket, &self.filters, &self.search.read(cx).value())
            .into_iter()
            .enumerate()
            .map(|(at, card)| self.card(first + at, card, now, cx))
            .collect();
        let empty = rows.is_empty().then(|| {
            div()
                .px_1()
                .py_2()
                .text_xs()
                .text_color(muted)
                .child(tr("None"))
        });
        let count = rows.len();
        div()
            .id(("board-column", bucket as usize))
            .debug_selector(move || format!("board-column-{bucket:?}-{count}"))
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(264.))
            .h_full()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted.opacity(0.3))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(muted)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(bucket.name()).to_uppercase())
                    .child(div().flex_1())
                    .child(count.to_string()),
            )
            .child(
                div()
                    .id(("board-cards", bucket as usize))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .px_2()
                    .pb_2()
                    .overflow_y_scroll()
                    .children(empty)
                    .children(rows),
            )
    }

    /// The screen of the terminal, which takes the keys once it is pressed.
    fn screen(&self, view: Entity<TerminalView>, cx: &Context<Self>) -> AnyElement {
        let screen = TerminalView::mirror(&view, self.preview.clone(), 12., cx);
        let back = view.clone();
        let forth = view.clone();
        div()
            .id("board-preview")
            .debug_selector(|| "board-preview".to_owned())
            .track_focus(&self.preview)
            .key_context(PREVIEW)
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .mx_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .children(screen)
            .on_click(cx.listener(|this, _, window, cx| this.preview.focus(window, cx)))
            .on_key_down(move |event, window, cx| {
                view.update(cx, |view, cx| view.type_key(event, window, cx));
            })
            .on_action(move |_: &SendTab, _, cx| forth.read(cx).type_tab(false))
            .on_action(move |_: &SendBackTab, _, cx| back.read(cx).type_tab(true))
            .into_any_element()
    }

    /// The dialog of the card that is opened: its terminal, and the way to it.
    fn dialog(&self, card: &Card<Key>, cx: &Context<Self>) -> Option<Div> {
        let shown = self.opened.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let view = self
            .workbench
            .upgrade()
            .and_then(|w| w.read(cx).dashboard_view(shown.key, cx));
        let key = card.key;
        let body = view.map_or_else(
            || {
                div()
                    .flex_1()
                    .px_3()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("This terminal is closed."))
                    .children(card.answered.clone())
                    .into_any_element()
            },
            |view| self.screen(view, cx),
        );
        let state = match card.status {
            Status::Waiting => "Needs You",
            Status::Working => "Working",
            Status::Done => "Done",
            Status::Failed => "Failed",
            Status::Running => "Idle",
        };
        Some(
            div()
                .occlude()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(cx.theme().background.opacity(0.7))
                .p_4()
                .child(
                    div()
                        .debug_selector(|| "board-dialog".to_owned())
                        .flex()
                        .flex_col()
                        .size_full()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(card.workspace.clone()),
                                )
                                .child(div().text_xs().text_color(muted).child(format!(
                                    "{} · {}",
                                    card.agent,
                                    tr(state)
                                )))
                                .child(div().flex_1())
                                .child(
                                    super::super::sidebar::small("board-dialog-close", IconName::X)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_card(window, cx);
                                        })),
                                ),
                        )
                        .child(body)
                        .child(
                            div().flex().flex_none().justify_end().px_3().py_2().child(
                                button("board-reveal", tr("Open worktree"), false, cx)
                                    .debug_selector(|| "board-reveal".to_owned())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.reveal(key, window, cx);
                                    })),
                            ),
                        ),
                ),
        )
    }
}

/// How long ago `since` was, as a card says it.
fn age_said(since: u64, now: u64) -> String {
    ago(since, now).map_or_else(
        || tr("just now").to_owned(),
        |(count, unit)| format!("{count}{unit}"),
    )
}

/// A small thing to press, lit when it is chosen.
fn chip(id: impl Into<ElementId>, said: String, on: bool, cx: &App) -> Stateful<Div> {
    let id = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector)
        .px_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .text_xs()
        .cursor_pointer()
        .when(on, |chip| chip.bg(cx.theme().accent))
        .child(said)
}

impl Render for AgentBoard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(workbench) = self.workbench.upgrade() else {
            return div().id("agent-board");
        };
        let config = workbench.read(cx).dashboard.config;
        let visible: Vec<Card<Key>> = workbench
            .read(cx)
            .dashboard
            .cards
            .iter()
            .filter(|card| card.bucket != Bucket::Idle || config.show_idle)
            .cloned()
            .collect();
        // The dialog stays while its card moves, and also when the agent is gone, until it is closed.
        let dialog_card = self.opened.as_ref().map(|opened| {
            let all = &workbench.read(cx).dashboard.cards;
            all.iter()
                .find(|card| card.key == opened.key)
                .unwrap_or(opened)
                .clone()
        });
        if let Some(card) = &dialog_card
            && card.unseen
        {
            // It changed while it is watched.
            let key = card.key;
            let workbench = self.workbench.clone();
            cx.defer(move |cx| {
                let _ = workbench.update(cx, |this, cx| this.ack_agent(key, cx));
            });
        }
        let now = super::super::now();
        let search = self.search.read(cx).value();
        let buckets = Bucket::ALL
            .into_iter()
            .filter(|&bucket| bucket != Bucket::Idle || config.show_idle);
        let mut first = 0;
        let columns: Vec<_> = buckets
            .map(|bucket| {
                let column = self.column(bucket, &visible, first, now, cx);
                first += lane(&visible, bucket, &self.filters, &search).len();
                column
            })
            .collect();
        let mut context = KeyContext::default();
        context.add(CONTEXT);
        if self.popout {
            context.add(OWN_WINDOW);
        }
        div()
            .id("agent-board")
            .debug_selector(|| "agent-board".to_owned())
            .track_focus(&self.focus)
            .key_context(context)
            .occlude()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font(crate::look::font(cx))
            .on_action(cx.listener(|this, _: &DismissBoard, window, cx| {
                this.dismiss(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindAgent, window, cx| {
                this.search.update(cx, |input, cx| input.focus(window, cx));
            }))
            .on_action(cx.listener(|_, _: &CloseBoardWindow, window, _| {
                window.remove_window();
            }))
            .child(self.header(visible.len(), cx))
            .child(self.toolbar(first, visible.len(), cx))
            .children(self.chips(cx))
            .child(
                div()
                    .id("board-columns")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .p_3()
                    .overflow_x_scroll()
                    .children(columns),
            )
            .children(match self.menu {
                Some(Menu::Filter) => Some(self.filter_menu(&visible, cx).into_any_element()),
                Some(Menu::Settings) => Some(Self::settings_menu(config, cx).into_any_element()),
                None => None,
            })
            .children(dialog_card.and_then(|card| self.dialog(&card, cx)))
    }
}
