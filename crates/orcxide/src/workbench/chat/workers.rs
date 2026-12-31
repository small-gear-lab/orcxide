// The dock of the workers of a chat and the answering of their permission requests from it follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/native-chat/tools/tasks/dock/ (WorkerDockRow.tsx, worker-dock-row-words.ts,
//   worker-dock-labels.ts, worker-dock-summary.ts, WorkerDockRowDetail.tsx, WorkerDockHeadActions.tsx,
//   WorkerDockFailureStrip.tsx, WorkerDockElsewhereRows.tsx, use-worker-dock-owner-actions.ts)
//   src/renderer/src/components/native-chat/worker-approvals/NativeChatWorkerApprovals.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The workers that the agent of a chat started: what each is doing and waits to be allowed, and the user's Stop
//! and Clear.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use gpui_kit::component::input::TextareaState;
use gpui_kit::component::tooltip::Tooltip;

use crate::cli::{Answered, Dock, DockRow, DockState, How, Mail, SessionWorker, Started};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::automations::words::relative;
use crate::workbench::children::descendants;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

/// A failure reason that is longer than this is folded, with "Show more".
const FOLDED_LINES: usize = 4;

/// What the dock of a chat shows.
#[derive(Default, PartialEq, Eq)]
pub(super) struct Docked {
    dock: Dock,
    /// The titles of the chats of `dock.elsewhere`, in its order.
    titles: Vec<String>,
    /// The time the ages are counted from.
    now: i64,
    /// Why a Stop or Clear failed, and what Retry does again.
    failure: Option<(String, Option<Action>)>,
    /// The permission request that "Show" picked, else the oldest is shown.
    picked: Option<String>,
    /// The messages to the agent of the chat.
    pub(super) mail: Vec<Mail>,
    /// The waiting message that is being edited, with its field.
    pub(super) editing: Option<(String, Entity<TextareaState>)>,
    /// What the chat that gave this one its task is called.
    pub(super) coordinator: Option<String>,
}

impl Docked {
    /// What the dock says of the worker of the Dispatch `id`.
    pub(super) fn row(&self, id: &str) -> Option<&DockRow> {
        self.dock.rows.iter().find(|row| row.dispatch == id)
    }
}

/// What the user does to workers from the dock.
#[derive(Clone, PartialEq, Eq)]
enum Action {
    Stop(String),
    Clear(Vec<String>),
}

/// How long something has run: "45s", "3m 5s", "1h 2m".
/// What is left, as m:ss, before the agent decides on its own; nothing once past or unknown.
fn time_left(asked: &crate::cli::Asked, now: i64) -> Option<String> {
    let left = asked.expires_at? - now;
    (left > 0).then(|| format!("{}:{:02}", left / 60, left % 60))
}

/// A model as its own chat's header says it: `claude-opus-4-1-20250805` is "Opus 4.1".
fn model_label(model: &str) -> String {
    let model = model.trim();
    if let Some(version) = model.strip_prefix("gpt-") {
        return format!("GPT-{version}");
    }
    let Some(rest) = model.strip_prefix("claude-") else {
        return model.to_owned();
    };
    let mut parts = rest
        .split('-')
        .filter(|part| part.len() != 8 || part.parse::<u32>().is_err());
    let Some(family) = parts.next() else {
        return model.to_owned();
    };
    let mut letters = family.chars();
    let family: String = letters
        .next()
        .map(|c| c.to_ascii_uppercase())
        .into_iter()
        .chain(letters)
        .collect();
    let version = parts.collect::<Vec<_>>().join(".");
    format!("{family} {version}").trim_end().to_owned()
}

fn elapsed(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else {
        format!("{rest}s")
    }
}

fn worker_count(count: usize) -> String {
    if count == 1 {
        tr("1 worker").to_owned()
    } else {
        trf("{} workers", &[&count.to_string()])
    }
}

/// What the head of the dock says: what needs the user, what failed, what runs, else how many there are.
fn chip(rows: &[DockRow]) -> String {
    let total = rows.len();
    let of = |wanted: fn(DockState) -> bool| rows.iter().filter(|row| wanted(row.state)).count();
    let failed = of(DockState::failed);
    let needs = of(|state| state == DockState::NeedsYou);
    let running = of(|state| matches!(state, DockState::Running | DockState::Starting));
    let count = |words: &'static str, count: usize| trf(words, &[&count.to_string()]);
    if failed > 0 && failed == total {
        return count("{} failed", failed);
    }
    if failed + needs > 0 {
        let parts = [
            (needs > 0).then(|| count("{} needs you", needs)),
            (failed > 0).then(|| count("{} failed", failed)),
            (failed + needs < total).then(|| worker_count(total)),
        ];
        return parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    }
    if running > 0 {
        count("{} running", running)
    } else {
        worker_count(total)
    }
}

/// What follows the title on the line of a worker: why it failed, or the state its mark would not say.
fn detail(row: &DockRow, now: i64) -> String {
    match row.state {
        DockState::Running => row
            .note
            .as_ref()
            .map_or_default(|(note, at)| format!("{note} {}", relative(*at, now))),
        DockState::Starting => String::new(),
        DockState::Failed => row
            .reason
            .as_deref()
            .map_or_default(|why| why.split_whitespace().collect::<Vec<_>>().join(" ")),
        DockState::NeedsYou => tr("Waiting on you").to_owned(),
        DockState::Coordinator => tr("Waiting on coordinator").to_owned(),
        DockState::Unexpected => tr("Stopped unexpectedly").to_owned(),
    }
}

/// How long running work has run, or how long ago anything else reached its state.
fn age(row: &DockRow, now: i64) -> String {
    match (row.state, row.started_at, row.changed_at) {
        (DockState::Running, Some(at), _) => elapsed(now - at),
        (_, _, Some(at)) => relative(at, now),
        _ => String::new(),
    }
}

/// A small button of the dock, which a press on does not reach the row under it.
fn small(
    id: String,
    label: &'static str,
    cx: &Context<Workbench>,
    press: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> AnyElement {
    button(SharedString::from(id.clone()), tr(label), false, cx)
        .text_xs()
        .debug_selector(move || id)
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            press(this, window, cx);
        }))
        .into_any_element()
}

impl Workbench {
    /// The workers that the terminal of the chat started, those of their own workers among them.
    pub(in crate::workbench) fn chat_workers(&self, pane: crate::layout::Id) -> Vec<Started> {
        let Some(session) = self.panes.get(&pane).and_then(|pane| pane.session) else {
            return Vec::new();
        };
        let workers = self.workers();
        descendants(&[session], &workers)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Read the workers of the chat again.
    pub(in crate::workbench) fn read_chat_workers(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.chat.as_ref().map(|chat| chat.pane) else {
            return;
        };
        let session = self.panes.get(&pane).and_then(|pane| pane.session);
        let dock = match (&self.backend, &self.bots.automations, session) {
            (crate::backend::Backend::Daemon(client), Some(store), Some(session)) => {
                crate::cli::dock(store, &client.since, session)
            }
            _ => Dock::default(),
        };
        let mail = match (&self.backend, &self.bots.automations, session) {
            (crate::backend::Backend::Daemon(client), Some(store), Some(session)) => {
                crate::cli::inbox(store, &client.since, session)
            }
            _ => Vec::new(),
        };
        let coordinator = match (&self.backend, &self.bots.automations, session) {
            (crate::backend::Backend::Daemon(client), Some(store), Some(session)) => {
                // One whose chat is closed has no name to be called by.
                crate::cli::coordinator_of(store, &client.since, session)
                    .filter(|session| self.panes.values().any(|p| p.session == Some(*session)))
                    .map(|session| self.title_of_session(session))
            }
            _ => None,
        };
        let titles = dock
            .elsewhere
            .iter()
            .map(|(session, _)| self.title_of_session(*session))
            .collect();
        let now = jiff::Timestamp::now().as_second();
        // Ages that are said in minutes need no drawing every second.
        // A countdown is said in seconds too.
        let running = dock.rows.iter().any(|row| {
            row.state == DockState::Running || row.asked.iter().any(|a| time_left(a, now).is_some())
        });
        let now = if running { now } else { now - now % 30 };
        if let Some(chat) = &mut self.chat
            && (chat.workers.dock != dock
                || chat.workers.titles != titles
                || chat.workers.mail != mail
                || chat.workers.coordinator != coordinator
                || chat.workers.now != now)
        {
            chat.workers.dock = dock;
            chat.workers.titles = titles;
            chat.workers.now = now;
            chat.workers.mail = mail;
            chat.workers.coordinator = coordinator;
            cx.notify();
        }
    }

    /// The workers that the shown chat started; none in the chat of a bot, whose page has them.
    pub(in crate::workbench) fn activity_workers(&self) -> &[SessionWorker] {
        match &self.chat {
            Some(chat) if self.bot_here().is_none() => &chat.workers.dock.all,
            _ => &[],
        }
    }

    pub(in crate::workbench) fn activity_chat_name(&self) -> String {
        let pane = self
            .chat
            .as_ref()
            .and_then(|chat| self.panes.get(&chat.pane));
        pane.and_then(|pane| pane.session).map_or_else(
            || tr("Untitled chat").to_owned(),
            |session| self.title_of_session(session),
        )
    }

    /// Whether the agent of the open worker of the Dispatch `id` is at work, and waits for nobody.
    pub(in crate::workbench) fn is_working(&self, id: &str) -> bool {
        let row = self.chat.as_ref().and_then(|chat| chat.workers.row(id));
        row.is_some_and(|row| matches!(row.state, DockState::Running | DockState::Starting))
    }

    /// What the chat of the terminal `session` is called.
    fn title_of_session(&self, session: u64) -> String {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let held = tabs.into_iter().find(|tab| {
            let panes = tab.layout.panes();
            panes
                .iter()
                .any(|id| self.panes.get(id).and_then(|p| p.session) == Some(session))
        });
        held.and_then(|tab| {
            let named = tab.custom_title.clone().or_else(|| tab.chat_name.clone());
            named.or_else(|| tab.name.clone())
        })
        .unwrap_or_else(|| tr("Untitled chat").to_owned())
    }

    /// "Stop" of a worker: it is asked about, naming what is lost.
    pub(in crate::workbench) fn ask_stop_worker(
        &mut self,
        dispatch: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (crate::backend::Backend::Daemon(client), Some(store)) =
            (&self.backend, &self.bots.automations)
        else {
            return;
        };
        let Some(plan) = crate::cli::stop_plan(store, &client.since, &dispatch) else {
            self.dock_failed(tr("Already stopped").to_owned(), None, cx);
            return;
        };
        let mut lines = vec![Line::Warning(
            tr("What runs in its terminal is stopped: the conversation on screen and any work it has not reported. Files stay.")
                .to_owned(),
        )];
        let helpers = plan.iter().filter(|(d, _)| *d != dispatch).count();
        if helpers > 0 {
            lines.push(Line::Warning(trf(
                "The workers that it started are stopped too: {}.",
                &[&helpers.to_string()],
            )));
        }
        let there = client.sessions().unwrap_or_default();
        let bound = crate::cli::bound_plan(store, &client.since, &plan, |id| there.contains(&id));
        let named: Vec<String> = bound
            .iter()
            .map(|&session| self.name_of_session(session, cx))
            .collect();
        if !named.is_empty() {
            lines.push(Line::Warning(trf(
                "These terminals close with it, ending what runs in them: {}.",
                &[&named.join(", ")],
            )));
        }
        let stop = Choice::new("stop-worker", "Stop", true, move |this, _, cx| {
            this.act_on_workers(&Action::Stop(dispatch.clone()), cx);
        });
        let title = trf("Stop {}?", &[name]);
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![stop], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn dock_failed(&mut self, message: String, retry: Option<Action>, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.workers.failure = Some((message, retry));
            cx.notify();
        }
    }

    fn act_on_workers(&mut self, action: &Action, cx: &mut Context<Self>) {
        let Some(store) = &self.bots.automations else {
            return;
        };
        let done = match (action, &self.backend) {
            (Action::Stop(dispatch), crate::backend::Backend::Daemon(client)) => {
                crate::cli::stop_worker(store, client, dispatch)
            }
            (Action::Stop(_), _) => return,
            (Action::Clear(dispatches), _) => crate::cli::clear_failed(store, dispatches),
        };
        if let Some(chat) = &mut self.chat {
            chat.workers.failure = None;
        }
        if let Err(problem) = done {
            self.dock_failed(problem, Some(action.clone()), cx);
        }
        self.read_chat_workers(cx);
        cx.notify();
    }

    /// Answer what a worker asks for, as the person who reads the chat.
    fn answer_worker(&mut self, approval: &str, allow: bool, cx: &mut Context<Self>) {
        let Some(store) = &self.bots.automations else {
            return;
        };
        match crate::cli::answer_approval(store, approval, allow) {
            Ok(()) => {}
            Err(problem) => self.sidebar.report(problem),
        }
        self.read_chat_workers(cx);
        cx.notify();
    }

    /// A worker: a press on it shows its terminal, or, where that is closed, why it failed.
    fn worker_row(chat: &Chat, at: usize, row: &DockRow, cx: &Context<Self>) -> Div {
        let now = chat.workers.now;
        let terminal = row.terminal;
        let key = format!("worker-detail-{}", row.dispatch);
        let open = terminal.is_none() && row.state.failed() && chat.opened.contains(&key);
        let facts = row.model.as_deref().map(model_label);
        let line = div()
            .id(("docked-worker", at))
            .when_some(facts, |line, facts| {
                line.tooltip(move |window, cx| Tooltip::new(facts.clone()).build(window, cx))
            })
            .debug_selector(move || format!("docked-worker-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .pl_4()
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{}: {}", row.agent, row.title)),
            )
            .child(
                div()
                    .max_w_1_2()
                    .truncate()
                    .when(row.state.failed(), |d| d.text_color(cx.theme().danger))
                    .child(detail(row, now)),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(age(row, now)),
            )
            .children((!row.state.failed()).then(|| {
                let (dispatch, name) = (row.dispatch.clone(), row.title.clone());
                small(
                    format!("worker-stop-{at}"),
                    "Stop",
                    cx,
                    move |this, window, cx| {
                        this.ask_stop_worker(dispatch.clone(), &name, window, cx);
                    },
                )
            }))
            .children(row.state.failed().then(|| {
                let dispatch = row.dispatch.clone();
                small(
                    format!("worker-clear-{at}"),
                    "Clear",
                    cx,
                    move |this, _, cx| {
                        this.act_on_workers(&Action::Clear(vec![dispatch.clone()]), cx);
                    },
                )
            }))
            .on_click(cx.listener({
                let key = key.clone();
                move |this, _, window, cx| match terminal {
                    Some(session) => this.show_worker(session, window, cx),
                    None => this.toggle_row(&key, cx),
                }
            }));
        let why = open.then(|| {
            let whole = format!("{key}-whole");
            let shown = chat.opened.contains(&whole);
            let text = row
                .reason
                .clone()
                .unwrap_or_else(|| tr("No failure details available.").to_owned());
            let long = text.lines().count() > FOLDED_LINES || text.len() > FOLDED_LINES * 80;
            div()
                .debug_selector(move || format!("worker-why-{at}"))
                .ml_8()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .when(!shown, |d| d.line_clamp(FOLDED_LINES))
                        .child(text),
                )
                .when(long, |d| {
                    let label = if shown { "Show less" } else { "Show more" };
                    d.child(small(
                        format!("worker-more-{at}"),
                        label,
                        cx,
                        move |this, _, cx| {
                            this.toggle_row(&whole, cx);
                        },
                    ))
                })
        });
        div().flex().flex_col().gap_1().child(line).children(why)
    }

    /// One permission request of a worker, with its buttons.
    fn worker_question_card(
        at: usize,
        n: usize,
        row: &DockRow,
        first: &crate::cli::Asked,
        now: i64,
        cx: &Context<Self>,
    ) -> Div {
        let countdown = time_left(first, now).map(|left| {
            div()
                .debug_selector(|| "worker-countdown".to_owned())
                .text_xs()
                .child(trf(
                    "Claude denies it on its own in {} if nobody answers.",
                    &[&left],
                ))
        });
        let choose = |id: &'static str, label: &str, primary: bool, allow: bool| {
            let approval = first.id.clone();
            button(id, label.to_owned(), primary, cx)
                .debug_selector(move || format!("{id}-{at}-{n}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.answer_worker(&approval, allow, cx);
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(trf("{} · Waiting on you", &[&row.title])),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(trf("Allow {}?", &[&first.title])),
            )
            .child(
                div()
                    .id("worker-asks")
                    .max_h(px(128.))
                    .overflow_y_scroll()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(first.detail.clone()),
            )
            .children(countdown)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(choose("worker-allow", tr("Allow"), true, true))
                    .child(choose("worker-deny", tr("Deny"), false, false)),
            )
    }

    /// What the workers wait to be allowed: the oldest, or the one picked, as a card, and the others as lines.
    fn worker_questions(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let mut asked: Vec<(usize, usize, &DockRow, &crate::cli::Asked)> = chat
            .workers
            .dock
            .rows
            .iter()
            .enumerate()
            .flat_map(|(at, row)| {
                row.asked
                    .iter()
                    .enumerate()
                    .map(move |(n, asked)| (at, n, row, asked))
            })
            .collect();
        asked.sort_by_key(|(_, _, row, _)| row.changed_at);
        let picked = chat.workers.picked.as_deref();
        let shown = asked
            .iter()
            .position(|(.., a)| picked == Some(a.id.as_str()))
            .unwrap_or(0);
        if asked.is_empty() {
            return None;
        }
        let (at, n, row, first) = asked.remove(shown);
        let card = Self::worker_question_card(at, n, row, first, chat.workers.now, cx);
        let more = (!asked.is_empty()).then(|| {
            div()
                .text_xs()
                .child(trf("{} more waiting on you", &[&asked.len().to_string()]))
        });
        let others = asked.iter().enumerate().map(|(i, (_, _, row, asked))| {
            let id = asked.id.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{} · {}", row.title, asked.title)),
                )
                .child(small(
                    format!("worker-show-{i}"),
                    "Show",
                    cx,
                    move |this, _, cx| {
                        if let Some(chat) = &mut this.chat {
                            chat.workers.picked = Some(id.clone());
                            cx.notify();
                        }
                    },
                ))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .ml_4()
                .child(card)
                .children(more)
                .children(others),
        )
    }

    /// The record of each permission that was answered, where in the conversation the worker asked, by its time.
    pub(super) fn answered_notes(chat: &Chat, cx: &Context<Self>) -> Vec<(usize, AnyElement)> {
        let records = &chat.workers.dock.answered;
        if records.is_empty() {
            return Vec::new();
        }
        let starts = super::row_times(chat);
        records
            .iter()
            .enumerate()
            .map(|(at, record)| {
                let place = crate::workbench::bot_results::place(&starts, record.at);
                (place, Self::answered_row(chat, at, record, cx))
            })
            .collect()
    }

    fn answered_row(chat: &Chat, at: usize, record: &Answered, cx: &Context<Self>) -> AnyElement {
        let parts: [&str; 2] = [&record.tool, &record.task];
        let said = match record.how {
            How::You(true) => trf("You allowed {} for {}", &parts),
            How::You(false) => trf("You denied {} for {}", &parts),
            How::Coordinator(true) => trf("Coordinator allowed {} for {}", &parts),
            How::Coordinator(false) => trf("Coordinator denied {} for {}", &parts),
            How::Unnamed => trf("{} for {} closed without a recorded answer", &parts),
            How::Lapsed => trf("{} for {} denied automatically after 2:00", &parts),
            How::WaitsInTerminal => trf("{} for {} waits in its terminal", &parts),
            How::WorkerEnded => trf("{} for {} closed: the worker ended", &parts),
        };
        let key = format!("answered-{}", record.id);
        let open = chat.opened.contains(&key);
        let reason = record.reason.as_ref().map(|(text, sent)| {
            let label = if *sent {
                tr("Reason, sent as a message")
            } else {
                tr("Coordinator's reason")
            };
            div().child(label).child(div().child(text.clone()))
        });
        let under = open.then(|| {
            div()
                .debug_selector(move || format!("answered-detail-{at}"))
                .ml_4()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(record.detail.clone()),
                )
                .children(reason)
        });
        div()
            .flex()
            .flex_col()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .id(("answered", at))
                    .debug_selector(move || format!("answered-{at}"))
                    .cursor_pointer()
                    .child(said)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx))),
            )
            .children(under)
            .into_any_element()
    }

    /// The line under the dock for a Stop or Clear that failed.
    fn worker_failure(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let (message, retry) = chat.workers.failure.clone()?;
        Some(
            div()
                .debug_selector(|| "worker-failure".to_owned())
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(message))
                .children(retry.map(|action| {
                    small(
                        "worker-retry".to_owned(),
                        "Retry",
                        cx,
                        move |this, _, cx| {
                            this.act_on_workers(&action, cx);
                        },
                    )
                }))
                .child(small(
                    "worker-dismiss".to_owned(),
                    "Dismiss",
                    cx,
                    |this, _, cx| {
                        if let Some(chat) = &mut this.chat {
                            chat.workers.failure = None;
                            cx.notify();
                        }
                    },
                )),
        )
    }

    pub(super) fn workers_dock(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let dock = &chat.workers.dock;
        let running: usize = dock.elsewhere.iter().map(|(_, count)| count).sum();
        if dock.rows.is_empty() && running == 0 {
            return Self::worker_failure(chat, cx);
        }
        let title = match (dock.rows.is_empty(), running) {
            (false, 0) => chip(&dock.rows),
            (false, _) => format!("{} · +{running}", chip(&dock.rows)),
            (true, _) => trf("{} running", &[&running.to_string()]),
        };
        let open = chat.opened.contains("docked-workers")
            || dock.rows.iter().any(|row| !row.asked.is_empty());
        let clearable: Vec<String> = dock
            .rows
            .iter()
            .filter(|row| row.state.failed())
            .map(|row| row.dispatch.clone())
            .collect();
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("docked-workers")
                    .debug_selector(|| "docked-workers".to_owned())
                    .flex()
                    .flex_1()
                    .gap_1()
                    .cursor_pointer()
                    .child(if open { "▾" } else { "▸" })
                    .child(title)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_row("docked-workers", cx))),
            )
            .when(open && clearable.len() >= 2, |head| {
                head.child(small(
                    "workers-clear-failed".to_owned(),
                    "Clear failed",
                    cx,
                    move |this, _, cx| {
                        this.act_on_workers(&Action::Clear(clearable.clone()), cx);
                    },
                ))
            });
        let rows = dock.rows.iter().enumerate();
        let rows = rows.map(|(at, row)| Self::worker_row(chat, at, row, cx));
        let elsewhere = dock.elsewhere.iter().zip(&chat.workers.titles).enumerate();
        let elsewhere = elsewhere.map(|(at, (&(session, count), title))| {
            div()
                .id(("docked-elsewhere", at))
                .debug_selector(move || format!("docked-elsewhere-{at}"))
                .flex()
                .gap_2()
                .pl_4()
                .cursor_pointer()
                .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(worker_count(count)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_session(session, window, cx);
                }))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(head)
                .when(open, |shown| {
                    shown.child(
                        div()
                            .id("docked-worker-list")
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_h(px(240.))
                            .overflow_y_scroll()
                            .children(rows)
                            .children(elsewhere),
                    )
                })
                .children(Self::worker_questions(chat, cx))
                .children(Self::worker_failure(chat, cx)),
        )
    }

    /// Show the two workers that failed, `ctx_1` and `ctx_2`.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_has_failed_workers(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            let failed = |dispatch: &str| DockRow {
                dispatch: dispatch.to_owned(),
                terminal: None,
                title: "mend the roof".to_owned(),
                agent: "codex".to_owned(),
                model: None,
                state: DockState::Failed,
                started_at: None,
                changed_at: None,
                reason: Some("the roof fell in".to_owned()),
                note: None,
                asked: Vec::new(),
            };
            chat.workers.dock.rows = vec![failed("ctx_1"), failed("ctx_2")];
        }
        cx.notify();
    }

    /// Show a worker that waits for `apr_1`.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_has_worker(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.workers.dock.rows = vec![DockRow {
                dispatch: "ctx_1".to_owned(),
                terminal: None,
                title: "mend the roof".to_owned(),
                agent: "codex".to_owned(),
                model: None,
                state: DockState::NeedsYou,
                started_at: None,
                changed_at: None,
                reason: None,
                note: None,
                asked: vec![crate::cli::Asked {
                    id: "apr_1".to_owned(),
                    title: "Bash".to_owned(),
                    detail: "make".to_owned(),
                    expires_at: Some(2_000_000_000),
                }],
            }];
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::model_label;

    #[test]
    fn a_model_is_said_by_its_family_and_version() {
        assert_eq!(model_label("claude-opus-4-1-20250805"), "Opus 4.1");
        assert_eq!(model_label("claude-sonnet-5"), "Sonnet 5");
        assert_eq!(model_label("gpt-5.2"), "GPT-5.2");
        assert_eq!(model_label("opus"), "opus");
    }
}
