// Grouping, order, the `repo:` and `path:` filters, the latest turns and deletion follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/ai-vault/session-display/ai-vault-session-filters.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-delete-action.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The past sessions of the agents in the right sidebar: when each was, what was said last, filters, grouped and
//! ordered, with the latest turns of one, and its deletion.

use std::fs;
use std::path::{Path, PathBuf};

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    ConversationSought, Message, Roots, Session, conversation, delete_session,
    search_conversations, session_cache, session_is_deletable, sessions,
};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::palette::SESSIONS;
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};
use crate::status::session_file;

/// How long the filter rests before the conversations are read for it.
const RESTS: Duration = Duration::from_millis(300);

/// How many rows are listed.
const LISTED: usize = 100;

/// How many of the last things said are shown of one.
const TURNS: usize = 6;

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
        return tr("Unknown").to_owned();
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

/// Whether `session` of the project `project` fits `query`: every `repo:` word in the name of its project, every
/// `path:` word in its directory or file, and every other word as [`matches`] says.
fn fits(session: &Session, project: Option<&str>, query: &str) -> bool {
    let mut words = Vec::new();
    for word in query.split_whitespace() {
        let lower = word.to_lowercase();
        if let Some(wanted) = lower.strip_prefix("repo:") {
            let label =
                project.map_or_else(|| folder_label(session.directory.as_deref()), str::to_owned);
            if !label.to_lowercase().contains(wanted) {
                return false;
            }
        } else if let Some(wanted) = lower.strip_prefix("path:") {
            let directory = session.directory.as_ref();
            let directory = directory.map_or_default(|d| d.display().to_string());
            let both = format!("{directory} {}", session.file.display());
            if !both.to_lowercase().contains(wanted) {
                return false;
            }
        } else {
            words.push(word);
        }
    }
    matches(session, &words.join(" "))
}

/// The last things said by the user and the agent, the oldest first.
fn latest(messages: Vec<Message>) -> Vec<(bool, String)> {
    let mut turns: Vec<_> = messages
        .into_iter()
        .rev()
        .filter(|message| !message.tool && message.aside.is_none() && !message.text.is_empty())
        .take(TURNS)
        .map(|message| {
            let text = message.text.chars().take(600).collect();
            (message.from_user, text)
        })
        .collect();
    turns.reverse();
    turns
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
                query: query.clone(),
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
                    || (past.full.0 == query && past.full.1.contains(&session.id))
            })
            .collect();
        wanted.sort_by_key(|(_, (_, session))| {
            std::cmp::Reverse(match past.order {
                Order::Updated => session.modified,
                Order::Created => session.created,
            })
        });
        wanted.truncate(LISTED);
        // Those of one group together, the groups in the order of their first.
        let mut groups: Vec<(String, Vec<&Found>)> = Vec::new();
        for (project, found) in wanted {
            let session = &found.1;
            let label = match past.group {
                Group::Agent => session.agent.to_owned(),
                Group::Folder => folder_label(session.directory.as_deref()),
                Group::Project => project
                    .map_or_else(|| folder_label(session.directory.as_deref()), str::to_owned),
            };
            match groups.iter_mut().find(|(one, _)| *one == label) {
                Some((_, sessions)) => sessions.push(found),
                None => groups.push((label, vec![found])),
            }
        }
        let mut shown: Vec<AnyElement> = Vec::new();
        let mut at = 0;
        for (number, (label, sessions)) in groups.into_iter().enumerate() {
            shown.push(
                div()
                    .debug_selector(move || format!("past-group-{number}"))
                    .px_3()
                    .pt_2()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .child(label)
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
                agent.into(),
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
        let (agent, read_from) = (session.agent, file.clone());
        let reading = cx.background_spawn(async move { latest(conversation(agent, &read_from)) });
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

    /// Whether a tab here goes on with this session.
    fn session_is_open(&self, session: &Session) -> bool {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.filter_map(|tab| tab.status_file.as_deref())
            .filter_map(|file| fs::read_to_string(session_file(file)).ok())
            .any(|id| id.trim() == session.id)
    }

    /// Ask before a session is deleted: it cannot be got back.
    pub(super) fn ask_session_deletion(
        &mut self,
        account: Option<String>,
        session: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session_is_open(&session) {
            if let Some(past) = &mut self.past {
                past.said = Some("This session is open in a tab. Close the tab first.");
            }
            cx.notify();
            return;
        }
        let lines = vec![Line::Warning(trf(
            "“{}” will be deleted. Once deleted, it will no longer be resumable from {}'s own command line either.",
            &[&session.title, session.agent],
        ))];
        let delete = Choice::new("delete-session", "Delete", true, move |this, _, cx| {
            this.delete_past(account.clone(), session.clone(), cx);
        });
        let ticket = self.next_id();
        let title = tr("Delete session").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn delete_past(&self, account: Option<String>, session: Session, cx: &Context<Self>) {
        let places = self.session_places();
        let Some((_, roots)) = places.into_iter().find(|(of, _)| *of == account) else {
            return;
        };
        let file = session.file.clone();
        let deleting = cx
            .background_spawn(async move { delete_session(&roots, &session, Path::new("codex")) });
        cx.spawn(async move |this, cx| {
            let done = deleting.await;
            let _ = this.update(cx, |this, cx| {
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
        let deletable = places
            .iter()
            .any(|(of, roots)| *of == account && session_is_deletable(roots, session));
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
                    .child(format!("{}{of}{place}", session.agent)),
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
            .context_menu(move |menu, _, _| {
                let (account, session, workbench) = handed.clone();
                let gone = (account.clone(), session.clone());
                let menu = menu.item(entry(
                    &workbench,
                    "Hand off to agent",
                    move |this, window, cx| {
                        this.hand_off_session(account.as_deref(), &session, window, cx);
                    },
                ));
                if !deletable {
                    return menu;
                }
                menu.item(entry(&workbench, "Delete", move |this, window, cx| {
                    this.ask_session_deletion(gone.0.clone(), gone.1.clone(), window, cx);
                }))
            })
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
        list.children(turns.iter().map(|(from_user, text)| {
            let who = if *from_user { "You" } else { "Agent" };
            div()
                .flex()
                .flex_col()
                .child(div().text_color(muted).child(tr(who)))
                .child(text.clone())
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use orcxide_core::Session;

    use super::{fits, folder_label, time_ago};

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
