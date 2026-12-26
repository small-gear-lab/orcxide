//! The past sessions of the agents in the right sidebar: when each was, what was said last, and a filter.

use std::path::PathBuf;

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
    ConversationSought, Roots, Session, search_conversations, session_cache, sessions,
};

use super::Workbench;
use super::palette::SESSIONS;
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};

/// How long the filter rests before the conversations are read for it.
const RESTS: Duration = Duration::from_millis(300);

/// How many rows are listed.
const LISTED: usize = 100;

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
        let shown = in_scope
            .filter(|(_, session)| past.agent.is_none_or(|agent| agent == session.agent))
            .filter(|(_, session)| {
                matches(session, &query)
                    || (past.full.0 == query && past.full.1.contains(&session.id))
            })
            .take(LISTED)
            .enumerate()
            .map(|(at, (account, session))| Self::past_row(at, account.clone(), session, cx))
            .collect::<Vec<_>>();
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

    fn past_row(
        at: usize,
        account: Option<String>,
        session: &Session,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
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
            .on_click(cx.listener(move |this, _, window, cx| {
                this.resume_session(account.as_deref(), &resumed, window, cx);
            }))
            .context_menu(move |menu, _, _| {
                let (account, session, workbench) = handed.clone();
                menu.item(entry(
                    &workbench,
                    "Hand off to agent",
                    move |this, window, cx| {
                        this.hand_off_session(account.as_deref(), &session, window, cx);
                    },
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::time_ago;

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
