// Grouping, order, the `repo:` and `path:` filters, the latest turns and deletion follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/ai-vault/session-display/ai-vault-session-filters.ts
//   src/shared/ai-vault/session-display/ai-vault-session-display.ts
//   src/shared/ai-vault/search/ai-vault-search-query-operators.ts
//   src/shared/ai-vault/contracts/ai-vault-types.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-list/AiVaultSessionDetails.tsx
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-deletability.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-delete-tabs.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-delete-action.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The past sessions of the agents in the right sidebar: when each was, what was said last, filters, grouped and
//! ordered, with the latest turns of one, and its deletion.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use std::collections::HashSet;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    AGENTS, ChatNotes, ConversationSought, Deleters, HomeChat, Message, Roots, Session,
    Undeletable, conversation, delete_session, find_command, search_conversations, session_cache,
    sessions, undeletable,
};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::palette::SESSIONS;
use super::sidebar_menu::entry;
use crate::cli::handover::Why;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::status::session_file;

/// How long the filter rests before the conversations are read for it.
const RESTS: Duration = Duration::from_millis(300);

/// How many rows are listed.
const LISTED: usize = 100;

/// How many of the last things said are shown of one.
const TURNS: usize = 3;

/// The longest query that is looked for, in bytes; a longer one finds nothing.
const QUERY: usize = 2 * 1024;

/// How often a tab of a session is waited for to let go of it, and for how long each time.
const RELEASE: (usize, u64) = (10, 500);

/// Orca's warning before a session is deleted.
const WARNING: &str = "\"{}\" will be deleted. Once deleted, it will no longer be resumable from {}'s own command line either.";

/// The name of an agent as the session history says it: that of the catalog, but for the one Orca shortens here.
fn agent_label(agent: &str) -> &str {
    let named = || AGENTS.iter().find(|one| one.id == agent);
    match agent {
        "qoder" => "Qoder",
        _ => named().map_or(agent, |one| one.name),
    }
}

/// What takes a file or a directory of a session away: the trash of the desktop, as in Orca. The tests leave that of
/// whoever runs them alone.
fn remover() -> fn(&Path) -> Result<(), String> {
    if cfg!(test) {
        |path| {
            let done = if path.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            };
            done.map_err(|error| error.to_string())
        }
    } else {
        |path| trash::delete(path).map_err(|error| error.to_string())
    }
}

/// Delete a session aside.
fn deletion(
    executor: &BackgroundExecutor,
    roots: &Roots,
    session: &Session,
    programs: &Deleters,
) -> Task<Result<(), String>> {
    let (roots, session, programs) = (roots.clone(), session.clone(), programs.clone());
    executor.spawn(async move { delete_session(&roots, &session, &programs, &remover()) })
}

/// The last things said: by the user or not, and what.
type Turns = Vec<(bool, String)>;

/// What the sessions are put under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Group {
    #[default]
    Project,
    Folder,
    Agent,
}

/// What they are ordered by, the latest first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Order {
    #[default]
    Updated,
    Created,
}

/// A past session, with the account it is of.
pub(super) type Found = (Option<String>, Session);

/// The panel of the past sessions.
pub(super) struct Past {
    /// Absent while they are read.
    found: Option<Vec<Found>>,
    pub(super) filter: Entity<InputState>,
    /// Only those of the agent with this id.
    agent: Option<&'static str>,
    /// Those of every directory, not only of the workspace.
    everywhere: bool,
    /// What the filter was last searched for in the whole of the conversations, and which of them say it.
    pub(super) full: (String, HashSet<String>),
    group: Group,
    order: Order,
    /// The one whose latest turns are shown, and these once they are read: by whom, and what.
    opened: Option<(PathBuf, Option<Turns>)>,
    /// What became of the last deletion.
    said: Option<&'static str>,
    _events: Subscription,
}

/// How long ago `then` was, as Orca says it. Both are seconds since 1970.
pub(super) fn time_ago(then: u64, now: u64) -> String {
    let minutes = now.saturating_sub(then) / 60;
    let (hours, days) = (minutes / 60, minutes / 1440);
    let months = days / 30;
    let (words, count) = match (minutes, hours, days, months) {
        (0, ..) => return tr("Just now").to_owned(),
        (_, 0, ..) => ("{}m ago", minutes),
        (_, _, 0, _) => ("{}h ago", hours),
        (_, _, _, 0) => ("{}d ago", days),
        (_, _, _, 1..12) => ("{}mo ago", months),
        _ => ("{}y ago", months / 12),
    };
    trf(words, &[&count.to_string()])
}

/// The day and the minute of `then`, in the zone of the machine.
fn date(then: u64) -> String {
    i64::try_from(then)
        .ok()
        .and_then(|then| Timestamp::from_second(then).ok())
        .map_or_default(|then| {
            TimeZone::system()
                .to_datetime(then)
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
}

/// The last two parts of a directory, which stand for a project that is not listed.
fn folder_label(directory: Option<&Path>) -> String {
    let Some(directory) = directory else {
        return tr("Unknown location").to_owned();
    };
    let parts: Vec<_> = directory
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    let last = parts[parts.len().saturating_sub(2)..].join("/");
    if last.is_empty() {
        directory.display().to_string()
    } else {
        last
    }
}

/// The words of a query. What is between quotes is one word, and so is what follows `repo:` or `path:`.
fn words(query: &str) -> Vec<(Option<&'static str>, String)> {
    let mut found = Vec::new();
    let mut rest = query.trim_start();
    while !rest.is_empty() {
        let operator = ["repo:", "path:"].into_iter().find(|operator| {
            rest.get(..operator.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(operator))
        });
        rest = &rest[operator.map_or(0, str::len)..];
        let quoted = rest
            .strip_prefix(['"', '\''])
            .zip(rest.chars().next())
            .and_then(|(inner, quote)| inner.split_once(quote));
        let (word, after) = quoted.unwrap_or_else(|| {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            rest.split_at(end)
        });
        let word = word.trim().to_lowercase();
        if !word.is_empty() {
            found.push((operator, word));
        }
        rest = after.trim_start();
    }
    found
}

/// Whether `session` of the project `project` fits `query`: every `repo:` word in the name of its project, every
/// `path:` word in its directory or file, and every other word in its title, id, agent, places or what was said.
fn fits(session: &Session, project: Option<&str>, query: &str) -> bool {
    query.len() <= QUERY && holds(session, project, words(query))
}

/// Whether what the full-text search found for `query` is within its `repo:` and `path:` words, as in Orca.
fn within(session: &Session, project: Option<&str>, query: &str) -> bool {
    let operators = words(query).into_iter().filter(|(o, _)| o.is_some());
    holds(session, project, operators.collect())
}

/// The words of `query` that are searched for in what was said.
fn said(query: &str) -> String {
    let free = words(query).into_iter().filter(|(o, _)| o.is_none());
    free.map(|(_, word)| word).collect::<Vec<_>>().join(" ")
}

fn holds(
    session: &Session,
    project: Option<&str>,
    words: Vec<(Option<&'static str>, String)>,
) -> bool {
    let directory = session.directory.as_ref();
    let directory = directory.map_or_default(|d| d.display().to_string().to_lowercase());
    let file = session.file.display().to_string().to_lowercase();
    words.into_iter().all(|(operator, word)| match operator {
        Some("repo:") => project
            .map_or_else(|| folder_label(session.directory.as_deref()), str::to_owned)
            .to_lowercase()
            .contains(&word),
        Some(_) => directory.contains(&word) || file.contains(&word),
        None => {
            [
                session.title.as_str(),
                &session.id,
                session.agent,
                agent_label(session.agent),
                &session.preview,
                &session.text,
            ]
            .into_iter()
            .any(|text| text.to_lowercase().contains(&word))
                || directory.contains(&word)
                || file.contains(&word)
        }
    })
}

/// The text of a turn or a title as two of them are compared.
fn compared(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Whether what the user said only says the title again.
fn repeats_title(title: &str, said: &str) -> bool {
    let (title, said) = (compared(title), compared(said));
    if title.is_empty() || said.is_empty() {
        return false;
    }
    let long = title.chars().count() >= 24 && said.chars().count() >= 24;
    title == said || long && (title.starts_with(&said) || said.starts_with(&title))
}

/// The last things said by the user and the agent, the oldest first; without a prompt that repeats the title, and
/// without one said twice in a row.
fn latest(messages: Vec<Message>, title: &str) -> Turns {
    let mut turns: Turns = messages
        .into_iter()
        .filter(|message| !message.tool && message.aside.is_none())
        .filter(|message| !message.text.trim().is_empty())
        .filter(|message| !message.from_user || !repeats_title(title, &message.text))
        .map(|message| {
            let text = message.text.chars().take(600).collect();
            (message.from_user, text)
        })
        .collect();
    turns.dedup_by(|a, b| a.0 == b.0 && compared(&a.1) == compared(&b.1));
    turns.split_off(turns.len().saturating_sub(TURNS))
}

/// Whether every word of `query` is in the title, the directory or what was said.
pub(super) fn matches(session: &Session, query: &str) -> bool {
    let place = session
        .directory
        .as_ref()
        .map_or_default(|d| d.to_string_lossy().to_lowercase());
    let title = session.title.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| title.contains(word) || place.contains(word) || session.text.contains(word))
}

/// Those of one group together, the groups in the order of their first; each with its heading.
fn grouped<'a>(
    wanted: Vec<(Option<&str>, &'a Found)>,
    group: Group,
) -> Vec<(String, Vec<&'a Found>)> {
    let mut groups: Vec<(String, String, Vec<&Found>)> = Vec::new();
    for (project, found) in wanted {
        let session = &found.1;
        let folder = || {
            let directory = session.directory.as_ref();
            let key = directory.map_or_default(|d| format!("folder:{}", d.display()));
            (key, folder_label(session.directory.as_deref()))
        };
        let (key, label) = match group {
            Group::Agent => (
                session.agent.to_owned(),
                agent_label(session.agent).to_owned(),
            ),
            Group::Folder => folder(),
            Group::Project => {
                project.map_or_else(folder, |name| (format!("project:{name}"), name.to_owned()))
            }
        };
        match groups.iter_mut().find(|(one, ..)| *one == key) {
            Some((.., sessions)) => sessions.push(found),
            None => groups.push((key, label, vec![found])),
        }
    }
    groups
        .into_iter()
        .map(|(_, label, sessions)| (label, sessions))
        .collect()
}

/// The menu of a session; `refused` is why it cannot be deleted.
fn row_menu(
    menu: PopupMenu,
    handed: &(Option<String>, Session, WeakEntity<Workbench>),
    refused: Option<String>,
) -> PopupMenu {
    let (account, session, workbench) = handed.clone();
    let gone = (account.clone(), session.clone());
    let menu = menu.item(entry(
        &workbench,
        "Hand off to agent",
        move |this, window, cx| {
            this.hand_off_session(account.as_deref(), &session, window, cx);
        },
    ));
    if let Some(why) = refused {
        let why = SharedString::from(why);
        let item = PopupMenuItem::element(move |_, _| {
            let why = why.clone();
            div()
                .id("delete-refused")
                .child(tr("Delete"))
                .tooltip(move |window, cx| Tooltip::new(why.clone()).build(window, cx))
        });
        return menu.item(item.disabled(true));
    }
    menu.item(entry(&workbench, "Delete", move |this, window, cx| {
        this.ask_session_deletion(gone.0.clone(), gone.1.clone(), window, cx);
    }))
}

impl Workbench {
    /// Read the past sessions again, and show them in the sidebar.
    pub(super) fn open_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.past.is_none() {
            let filter =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter sessions")));
            let events = cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search_past(cx);
                    cx.notify();
                }
            });
            self.past = Some(Past {
                found: None,
                filter,
                agent: None,
                everywhere: false,
                full: <(String, HashSet<String>)>::default(),
                group: Group::default(),
                order: Order::default(),
                opened: None,
                said: None,
                _events: events,
            });
        }
        let reading = self.read_past(cx);
        cx.spawn(async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(past) = &mut this.past {
                    past.found = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Search the whole of the conversations for the filter, when the typing rests.
    pub(super) fn search_past(&self, cx: &Context<Self>) {
        let Some(past) = &self.past else {
            return;
        };
        let query = past.filter.read(cx).value().to_string();
        if query.trim().is_empty() {
            return;
        }
        let places: Vec<Roots> = self.session_places().into_iter().map(|(_, r)| r).collect();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESTS).await;
            let same = |this: &Self, cx: &App| {
                let past = this.past.as_ref();
                past.is_some_and(|past| *past.filter.read(cx).value() == query)
            };
            if !this.update(cx, |this, cx| same(this, cx)).unwrap_or(false) {
                return;
            }
            let sought = ConversationSought {
                query: said(&query),
                ..ConversationSought::default()
            };
            let found = cx
                .background_spawn(async move { search_conversations(&places, &sought) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if same(this, cx)
                    && let Some(past) = &mut this.past
                {
                    past.full = (query.clone(), found.into_iter().map(|hit| hit.id).collect());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The sessions of the usual places and of each account, the latest first.
    pub(super) fn read_past(&self, cx: &Context<Self>) -> Task<Vec<Found>> {
        let places = self.session_places();
        cx.background_spawn(async move {
            let mut found: Vec<Found> = places
                .into_iter()
                .flat_map(|(account, roots)| {
                    sessions(&roots, SESSIONS, session_cache().as_deref())
                        .into_iter()
                        .map(move |session| (account.clone(), session))
                })
                .collect();
            found.sort_by_key(|(_, session)| std::cmp::Reverse(session.modified));
            found
        })
    }

    /// Go on with a past session in a new tab.
    pub(super) fn resume_session(
        &mut self,
        account: Option<&str>,
        session: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = account.map_or_else(
            || session.agent.to_owned(),
            |account| format!("{}:{account}", session.agent),
        );
        self.resume(&agent, &session.id, session.directory.clone(), window, cx);
    }

    /// The directory that "this workspace" means: that of the workspace, or where its terminal is.
    fn here(&self, cx: &App) -> Option<PathBuf> {
        self.workspace()
            .path
            .clone()
            .or_else(|| self.active_view()?.read(cx).working_directory())
    }

    pub(super) fn past_panel(&self, cx: &Context<Self>) -> Div {
        let panel = div().size_full().flex().flex_col().min_h_0();
        let Some(past) = &self.past else {
            return panel;
        };
        let here = self.here(cx);
        let everywhere = past.everywhere || here.is_none();
        let query = past.filter.read(cx).value().to_string();
        let in_scope = past.found.iter().flatten().filter(|(_, session)| {
            everywhere
                || session
                    .directory
                    .as_ref()
                    .zip(here.as_ref())
                    .is_some_and(|(directory, here)| directory.starts_with(here))
        });
        let mut agents: Vec<&'static str> =
            past.found.iter().flatten().map(|(_, s)| s.agent).collect();
        agents.sort_unstable();
        agents.dedup();
        let mut wanted: Vec<(Option<&str>, &Found)> = in_scope
            .filter(|(_, session)| past.agent.is_none_or(|agent| agent == session.agent))
            .map(|found| (self.project_name(&found.1), found))
            .filter(|(project, (_, session))| {
                fits(session, *project, &query)
                    || (past.full.0 == query
                        && past.full.1.contains(&session.id)
                        && within(session, *project, &query))
            })
            .collect();
        wanted.sort_by_key(|(_, (_, session))| {
            std::cmp::Reverse(match past.order {
                Order::Updated => session.modified,
                Order::Created => session.created,
            })
        });
        wanted.truncate(LISTED);
        let groups = grouped(wanted, past.group);
        let mut shown: Vec<AnyElement> = Vec::new();
        let mut at = 0;
        for (number, (label, sessions)) in groups.into_iter().enumerate() {
            shown.push(
                div()
                    .debug_selector(move || format!("past-group-{number}"))
                    .flex()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .pt_2()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .child(div().truncate().child(label))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(sessions.len().to_string()),
                    )
                    .into_any_element(),
            );
            for (account, session) in sessions {
                shown.push(self.past_row(at, account.clone(), session, past, cx));
                at += 1;
            }
        }
        let note = if past.found.is_none() {
            Some(tr("Reading sessions…"))
        } else {
            shown.is_empty().then(|| tr("No sessions found"))
        };
        panel
            .gap_1()
            .child(
                div()
                    .px_2()
                    .pt_1()
                    .child(Input::new(&past.filter).small().cleanable(true)),
            )
            .child(Self::past_filters(past, here.is_some(), &agents, cx))
            .child(Self::past_orders(past, cx))
            .children(past.said.map(|said| div().px_3().child(tr(said))))
            .children(note.map(|note| div().px_3().opacity(0.6).child(note)))
            .child(
                div()
                    .id("past-sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(shown),
            )
    }

    /// The choice of the directory and of the agent.
    fn past_filters(past: &Past, here: bool, agents: &[&'static str], cx: &Context<Self>) -> Div {
        let chip = |id: ElementId, label: SharedString, on: bool| {
            div()
                .id(id)
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(on, |chip| chip.bg(cx.theme().sidebar_accent))
                .when(!on, |chip| chip.text_color(cx.theme().muted_foreground))
                .child(label)
        };
        let scopes = here.then(|| {
            [(false, "This workspace"), (true, "All")].map(|(everywhere, label)| {
                chip(
                    ("scope", usize::from(everywhere)).into(),
                    tr(label).into(),
                    past.everywhere == everywhere,
                )
                .debug_selector(move || format!("scope-{everywhere}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(past) = &mut this.past {
                        past.everywhere = everywhere;
                        cx.notify();
                    }
                }))
            })
        });
        // One agent alone is nothing to choose between.
        let agents = agents.iter().filter(|_| agents.len() > 1).map(|&agent| {
            chip(
                ElementId::Name(format!("agent-{agent}").into()),
                agent_label(agent).to_owned().into(),
                past.agent == Some(agent),
            )
            .debug_selector(move || format!("agent-{agent}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(past) = &mut this.past {
                    past.agent = (past.agent != Some(agent)).then_some(agent);
                    cx.notify();
                }
            }))
        });
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .children(scopes.into_iter().flatten())
            .child(div().flex_1())
            .children(agents)
    }

    /// The name of the listed project that the session ran in.
    fn project_name(&self, session: &Session) -> Option<&str> {
        let directory = session.directory.as_ref()?;
        let projects = self.sidebar.projects.iter();
        projects
            .filter_map(|project| {
                let holds = project.worktrees.iter();
                let longest = holds
                    .filter(|w| directory.starts_with(&w.path))
                    .map(|w| w.path.as_os_str().len())
                    .max()?;
                Some((longest, project.repository.name.as_str()))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, name)| name)
    }

    /// The choice of what they are put under and ordered by.
    fn past_orders(past: &Past, cx: &Context<Self>) -> Div {
        let chip = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(on, |chip| chip.bg(cx.theme().sidebar_accent))
                .when(!on, |chip| chip.text_color(cx.theme().muted_foreground))
                .child(tr(label))
        };
        let groups = [
            ("group-project", "Project", Group::Project),
            ("group-folder", "Folder", Group::Folder),
            ("group-agent", "Agent", Group::Agent),
        ]
        .map(|(id, label, group)| {
            chip(id, label, past.group == group).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(past) = &mut this.past {
                    past.group = group;
                    cx.notify();
                }
            }))
        });
        let orders = [
            ("order-updated", "Last updated", Order::Updated),
            ("order-created", "Created", Order::Created),
        ]
        .map(|(id, label, order)| {
            chip(id, label, past.order == order).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(past) = &mut this.past {
                    past.order = order;
                    cx.notify();
                }
            }))
        });
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .px_2()
            .text_xs()
            .children(groups)
            .child(div().flex_1())
            .children(orders)
    }

    /// Show the latest turns of a session, or hide them.
    fn show_turns(&mut self, session: &Session, cx: &mut Context<Self>) {
        let Some(past) = &mut self.past else {
            return;
        };
        let file = session.file.clone();
        if past.opened.as_ref().is_some_and(|(one, _)| *one == file) {
            past.opened = None;
            cx.notify();
            return;
        }
        past.opened = Some((file.clone(), None));
        let (agent, read_from, title) = (session.agent, file.clone(), session.title.clone());
        let reading =
            cx.background_spawn(async move { latest(conversation(agent, &read_from), &title) });
        cx.spawn(async move |this, cx| {
            let turns = reading.await;
            let _ = this.update(cx, |this, cx| {
                let opened = this.past.as_mut().and_then(|past| past.opened.as_mut());
                if let Some((one, shown)) = opened
                    && *one == file
                {
                    *shown = Some(turns);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The panes whose agent goes on with this session.
    fn panes_of_session(&self, session: &Session) -> Vec<Id> {
        let holds = |file: Option<&PathBuf>| {
            file.and_then(|file| fs::read_to_string(session_file(file)).ok())
                .is_some_and(|id| id.trim() == session.id)
        };
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.flat_map(|tab| {
            let panes = tab.layout.panes();
            let only = panes.len() == 1;
            let whole = only && holds(tab.status_file.as_ref());
            panes.into_iter().filter(move |pane| {
                whole
                    || holds(
                        self.panes
                            .get(pane)
                            .and_then(|pane| pane.status_file.as_ref()),
                    )
            })
        })
        .collect()
    }

    /// Close the tabs and panes of a session; how many there were. With the last terminals the window would go, so a
    /// shell is opened first.
    fn close_session_panes(
        &mut self,
        session: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let panes = self.panes_of_session(session);
        if panes.is_empty() {
            return 0;
        }
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let last = tabs
            .flat_map(|tab| tab.layout.panes())
            .all(|pane| panes.contains(&pane));
        if last {
            self.open_shell_tab(window, cx);
        }
        self.close_panes(&panes, window, cx);
        panes.len()
    }

    /// A chat of a bot that was deleted leaves its open Runs to the Home Chat; a deleted Home Chat is replaced.
    fn let_go_of_deleted(&mut self, session: &Session) {
        let directory = session.directory.as_deref();
        let bot = directory.and_then(|path| self.bots.shown()?.of_home(path));
        let Some(bot) = bot else {
            return;
        };
        let home = HomeChat::read(&bot.home);
        if home.is_some_and(|home| home.session.as_deref() == Some(session.id.as_str()))
            && let Err(error) = ChatNotes::delete(&bot.home, &session.id)
        {
            self.sidebar.report(format!("chats.toml: {error}"));
        }
        self.hand_over_runs(&bot, Some(&session.id), None, Why::Deleted);
    }

    /// Ask before a session is deleted: it cannot be gone on with again.
    pub(super) fn ask_session_deletion(
        &mut self,
        account: Option<String>,
        session: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut lines = vec![Line::Warning(trf(
            WARNING,
            &[&session.title, agent_label(session.agent)],
        ))];
        if !self.panes_of_session(&session).is_empty() {
            lines.push(Line::Warning(tr("Its open tabs are closed.").to_owned()));
        }
        let delete = Choice::new("delete-session", "Delete", true, move |this, window, cx| {
            this.delete_past(account.clone(), session.clone(), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Delete").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_past(
        &self,
        account: Option<String>,
        session: Session,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let places = self.session_places();
        let Some((_, roots)) = places.into_iter().find(|(of, _)| *of == account) else {
            return;
        };
        let search = std::env::var_os("PATH").unwrap_or_default();
        let programs = Deleters {
            codex: PathBuf::from("codex"),
            opencode: find_command("opencode2", &search).unwrap_or_else(|| "opencode".into()),
        };
        let file = session.file.clone();
        cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let mut done = deletion(&executor, &roots, &session, &programs).await;
            // Codex keeps a session that is open: its tab is closed, and it is waited for to let go of it.
            let mut closed = false;
            for _ in 0..RELEASE.0 {
                if done.is_ok() || session.agent != "codex" {
                    break;
                }
                let shut = this.update_in(cx, |this, window, cx| {
                    this.close_session_panes(&session, window, cx)
                });
                closed |= shut.is_ok_and(|count| count > 0);
                if !closed {
                    break;
                }
                executor.timer(Duration::from_millis(RELEASE.1)).await;
                done = deletion(&executor, &roots, &session, &programs).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if done.is_ok() {
                    this.let_go_of_deleted(&session);
                    this.close_session_panes(&session, window, cx);
                }
                let Some(past) = &mut this.past else {
                    return;
                };
                if done.is_ok() {
                    if let Some(found) = &mut past.found {
                        found.retain(|(of, one)| *of != account || one.file != file);
                    }
                    past.said = Some("Session deleted");
                } else {
                    past.said = Some("Couldn't delete the session");
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn past_row(
        &self,
        at: usize,
        account: Option<String>,
        session: &Session,
        past: &Past,
        cx: &Context<Self>,
    ) -> AnyElement {
        let place = session
            .directory
            .as_ref()
            .and_then(|d| d.file_name())
            .map_or_default(|name| format!(" · {}", name.to_string_lossy()));
        let of = account.as_ref().map_or_default(|name| format!(" {name}"));
        let muted = cx.theme().muted_foreground;
        let when = date(session.modified);
        let resumed = session.clone();
        let handed = (account.clone(), session.clone(), cx.weak_entity());
        let places = self.session_places();
        let of_account = places.iter().find(|(of, _)| *of == account);
        // Why it cannot be deleted, said at the item that is greyed out.
        let refused = of_account
            .and_then(|(_, roots)| undeletable(roots, session))
            .map(|why| match why {
                Undeletable::Agent => trf(
                    "{} sessions can't be deleted from orcxide.",
                    &[agent_label(session.agent)],
                ),
                Undeletable::Session => {
                    tr("This session can't be deleted from orcxide.").to_owned()
                }
            });
        let opened = past.opened.as_ref().filter(|(one, _)| *one == session.file);
        let turns = opened.map(|(_, turns)| Self::turns(turns.as_deref(), cx));
        let shown = session.clone();
        let more = div()
            .id(("turns", at))
            .debug_selector(move || format!("past-turns-{at}"))
            .text_xs()
            .text_color(muted)
            .cursor_pointer()
            .child(tr("Latest turns"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.show_turns(&shown, cx);
            }));
        div()
            .id(("past", at))
            .debug_selector(move || format!("past-{at}"))
            .flex()
            .flex_col()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().sidebar_border)
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(session.title.clone()),
                    )
                    .child(
                        div()
                            .id("when")
                            .flex_none()
                            .text_color(muted)
                            .child(time_ago(session.modified, super::now()))
                            .tooltip(move |window, cx| {
                                Tooltip::new(when.clone()).build(window, cx)
                            }),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_color(muted)
                    .child(format!("{}{of}{place}", agent_label(session.agent))),
            )
            .child(
                div()
                    .line_clamp(2)
                    .text_color(muted)
                    .child(session.preview.clone()),
            )
            .child(more)
            .children(turns)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.resume_session(account.as_deref(), &resumed, window, cx);
            }))
            .context_menu(move |menu, _, _| row_menu(menu, &handed, refused.clone()))
            .into_any_element()
    }

    /// The latest turns of a session, under its row.
    fn turns(turns: Option<&[(bool, String)]>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let list = div()
            .debug_selector(|| "past-latest".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .pt_1()
            .text_xs();
        let Some(turns) = turns else {
            return list.child(div().text_color(muted).child(tr("Reading sessions…")));
        };
        if turns.is_empty() {
            let none = tr("No conversation preview available");
            return list.child(div().text_color(muted).child(none));
        }
        list.children(turns.iter().map(|(from_user, text)| {
            let who = if *from_user { "You" } else { "Agent" };
            div()
                .flex()
                .flex_col()
                .child(div().text_color(muted).child(tr(who)))
                .child(div().line_clamp(4).child(text.clone()))
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use orcxide_core::Session;

    use super::{fits, folder_label, time_ago, within};

    #[test]
    fn repo_and_path_words_look_at_the_project_and_the_places() {
        let session = Session {
            agent: "claude",
            id: "s".to_owned(),
            directory: Some(PathBuf::from("/home/u/work/shop")),
            title: "Fix the cart".to_owned(),
            modified: 0,
            created: 0,
            file: PathBuf::from("/home/u/.claude/projects/p/s.jsonl"),
            text: String::new(),
            preview: String::new(),
        };
        assert_eq!(
            folder_label(Some(Path::new("/home/u/work/shop"))),
            "work/shop"
        );
        assert!(fits(&session, Some("Store"), "repo:sto cart"));
        assert!(!fits(&session, Some("Store"), "repo:work"));
        assert!(fits(&session, None, "repo:work/sh path:projects/p"));
        assert!(!fits(&session, None, "repo:shop path:elsewhere"));
        assert!(fits(
            &session,
            None,
            "\"the cart\" path:'projects/p' claude"
        ));
        assert!(!fits(&session, None, "\"cart the\""));
        assert!(!fits(&session, None, &"a".repeat(3000)));
        // What the full text finds is held to the operators, and is searched for without them.
        assert!(within(&session, Some("Store"), "repo:sto nowhere"));
        assert!(!within(&session, Some("Store"), "repo:work nowhere"));
        assert_eq!(
            super::said("repo:sto \"the cart\" path:p now"),
            "the cart now"
        );
    }

    #[test]
    fn the_time_since_is_said_in_its_largest_unit() {
        let now = 100_000_000;
        let ago = |seconds| time_ago(now - seconds, now);
        assert_eq!(ago(59), "Just now");
        assert_eq!(ago(60), "1m ago");
        assert_eq!(ago(3600), "1h ago");
        assert_eq!(ago(86_400 * 29), "29d ago");
        assert_eq!(ago(86_400 * 30), "1mo ago");
        assert_eq!(ago(86_400 * 360), "1y ago");
    }
}
