// Grouping, order, scopes, view options, the `repo:` and `path:` filters, the latest turns, sub-agents, the menu of
// a session and deletion follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/ai-vault/session-display/ai-vault-session-filters.ts
//   src/shared/ai-vault/session-display/ai-vault-session-display.ts
//   src/shared/ai-vault/search/ai-vault-search-query-operators.ts
//   src/shared/ai-vault/contracts/ai-vault-types.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-list/AiVaultSessionDetails.tsx
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-deletability.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-delete-tabs.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-actions/ai-vault-session-delete-action.ts
// "Copy first prompt" and "Copy recent prompt" follow commit ac959917b:
//   src/renderer/src/components/right-sidebar/ai-vault/session-list/ai-vault-first-prompt-card.tsx
// The scopes, the view options, the sub-agents, the menu and the resume command follow commit 7873f6ff7:
//   src/renderer/src/components/right-sidebar/ai-vault/panel/AiVaultPanelControls.tsx
//   src/renderer/src/components/right-sidebar/ai-vault/scope/ai-vault-view-defaults.ts
//   src/renderer/src/components/right-sidebar/ai-vault/session-list/AiVaultSessionActionMenuItems.tsx
//   src/renderer/src/components/right-sidebar/ai-vault/session-list/AiVaultSessionSubagents.tsx
//   src/shared/ai-vault/resume/ai-vault-resume-command.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The past sessions of the agents in the right sidebar: when each was, what was said last, filters, grouped and
//! ordered, with the latest turns and sub-agents of one, its log, and its deletion.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    AGENTS, ChatNotes, ConversationSought, Deleters, HomeChat, ListedSubagent, Message, Roots,
    Session, SubagentState, Undeletable, conversation, delete_session, find_command,
    listed_subagents, resume_arguments, search_conversations, session_cache, sessions, undeletable,
};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::palette::SESSIONS;
use super::sidebar_menu::entry;
use crate::cli::handover::Why;
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::remotes::quoted;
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

/// What is shown under a session that is opened.
struct Details {
    turns: Turns,
    subagents: Vec<ListedSubagent>,
}

/// What the sessions are put under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Group {
    #[default]
    Project,
    Folder,
    Agent,
}

/// Which directories the listed sessions ran in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Workspace,
    Project,
    All,
}

/// What "View options" changes, and "Reset view" puts back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Shaped {
    /// The agents whose sessions are left out.
    hidden: HashSet<&'static str>,
    group: Group,
    hide_empty: bool,
}

impl Shaped {
    /// How many of its parts differ from the usual.
    fn changes(&self) -> usize {
        usize::from(!self.hidden.is_empty())
            + usize::from(self.group != Group::default())
            + usize::from(self.hide_empty)
    }
}

/// A choice of "View options".
#[derive(Clone)]
enum Change {
    Agents(HashSet<&'static str>),
    Agent(&'static str),
    Group(Group),
    HideEmpty,
    Reset,
}

impl Change {
    fn apply(self, view: &mut Shaped) {
        match self {
            Self::Agents(hidden) => view.hidden = hidden,
            Self::Agent(agent) => {
                if !view.hidden.remove(agent) {
                    view.hidden.insert(agent);
                }
            }
            Self::Group(group) => view.group = group,
            Self::HideEmpty => view.hide_empty = !view.hide_empty,
            Self::Reset => *view = Shaped::default(),
        }
    }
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
    scope: Scope,
    view: Shaped,
    /// What the filter was last searched for in the whole of the conversations, and which of them say it.
    pub(super) full: (String, HashMap<String, Evidence>),
    order: Order,
    /// The one whose details are shown, and these once they are read.
    opened: Option<(PathBuf, Option<Details>)>,
    /// What became of the last deletion.
    said: Option<&'static str>,
    _events: Subscription,
}

/// What was said in a conversation that the search found.
#[derive(Debug, Clone)]
pub(super) struct Evidence {
    from_user: bool,
    snippet: String,
}

/// How many characters stand before the first word that was found, as in Orca.
const LEAD: usize = 12;

/// Where the words are in `text`, whatever their case, in order and without overlap.
fn marks(text: &str, words: &[String]) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    for (start, _) in text.char_indices() {
        if found.last().is_some_and(|last| start < last.end) {
            continue;
        }
        let end = words.iter().filter_map(|word| {
            let mut wanted = word.chars().peekable();
            for (at, c) in text[start..].char_indices() {
                for low in c.to_lowercase() {
                    if wanted.next() != Some(low) {
                        return None;
                    }
                }
                if wanted.peek().is_none() {
                    return Some(start + at + c.len_utf8());
                }
            }
            None
        });
        if let Some(end) = end.max() {
            found.push(start..end);
        }
    }
    found
}

/// The snippet with little before its first word, which is so on the line that is shown; a word is not cut.
fn trimmed(snippet: &str, words: &[String]) -> String {
    let Some(first) = marks(snippet, words).first().map(|mark| mark.start) else {
        return snippet.to_owned();
    };
    let before: Vec<(usize, char)> = snippet[..first].char_indices().collect();
    if before.len() <= LEAD {
        return snippet.to_owned();
    }
    let from = before[before.len() - LEAD - 1].0;
    let after_space = snippet[from..first]
        .find(char::is_whitespace)
        .map_or(from, |space| from + space);
    format!("\u{2026}{}", snippet[after_space..].trim_start())
}

/// The line under a session that says why the search found it.
fn evidence(said: Option<&Evidence>, words: &[String], cx: &App) -> Div {
    let line = div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .line_clamp(2);
    let Some(said) = said else {
        return line.child(tr("Match in session metadata"));
    };
    let who = if said.from_user {
        format!("{}: ", tr("You"))
    } else {
        String::new()
    };
    let text = who.clone() + &trimmed(&said.snippet, words);
    let mark = HighlightStyle {
        background_color: Some(cx.theme().accent),
        font_weight: Some(FontWeight::MEDIUM),
        ..HighlightStyle::default()
    };
    let highlights: Vec<_> = marks(&text[who.len()..], words)
        .into_iter()
        .map(|found| (found.start + who.len()..found.end + who.len(), mark))
        .collect();
    line.child(StyledText::new(text).with_highlights(highlights))
}

/// Why the search of `past` found `session`; nothing when no word is searched.
fn why_found(session: &Session, past: &Past, cx: &App) -> Option<Div> {
    let query = past.filter.read(cx).value();
    let wanted: Vec<String> = words(&query)
        .into_iter()
        .filter(|(operator, _)| operator.is_none())
        .map(|(_, word)| word)
        .collect();
    (!wanted.is_empty()).then(|| {
        let found = (past.full.0 == *query).then(|| past.full.1.get(&session.id));
        evidence(found.flatten(), &wanted, cx)
    })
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

/// The day and the time of `then`, in the zone of the machine.
fn date(then: u64) -> String {
    i64::try_from(then)
        .ok()
        .and_then(|then| Timestamp::from_second(then).ok())
        .map_or_default(|then| crate::dates::full(TimeZone::system().to_datetime(then)))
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
                session.branch.as_deref().unwrap_or_default(),
                session.model.as_deref().unwrap_or_default(),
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

/// What the menu of a session needs.
#[derive(Clone)]
struct Handed {
    account: Option<String>,
    session: Session,
    workbench: WeakEntity<Workbench>,
    /// The command that takes it up again in a shell; absent when its agent is not installed.
    command: Option<String>,
    /// Why it cannot be deleted.
    refused: Option<String>,
}

/// The command that takes up `session` in a POSIX shell, from the directory it ran in.
fn resume_command(program: &str, environment: &[(String, String)], session: &Session) -> String {
    let words = resume_arguments(session.agent, &session.id)
        .into_iter()
        .map(|word| {
            if word.contains(session.id.as_str()) {
                quoted(&word)
            } else {
                word
            }
        });
    // Where an account keeps its sessions.
    let home = environment
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "CODEX_HOME" | "CLAUDE_CONFIG_DIR"))
        .map(|(name, value)| format!("{name}={}", quoted(value)));
    let command = home
        .chain([program.to_owned()])
        .chain(words)
        .collect::<Vec<_>>()
        .join(" ");
    match &session.directory {
        Some(directory) => format!("cd {} && {command}", quoted(&directory.to_string_lossy())),
        None => command,
    }
}

/// The first thing the user said in the conversation in `file`, or the `last`.
fn prompt_of(agent: &str, file: &Path, last: bool) -> Option<String> {
    let said = orcxide_core::conversation(agent, file);
    let mut prompts = said
        .into_iter()
        .filter(|m| m.from_user && !m.tool && m.aside.is_none() && !m.text.trim().is_empty());
    let prompt = if last {
        prompts.next_back()
    } else {
        prompts.next()
    };
    prompt.map(|m| m.text)
}

/// Read the conversation aside and put one of its prompts on the clipboard.
fn copy_prompt(label: &'static str, session: &Session, last: bool) -> PopupMenuItem {
    let (agent, file) = (session.agent, session.file.clone());
    PopupMenuItem::new(tr(label)).on_click(move |_, _, cx| {
        let file = file.clone();
        let read = cx.background_spawn(async move { prompt_of(agent, &file, last) });
        cx.spawn(async move |cx| {
            if let Some(prompt) = read.await {
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(prompt)));
            }
        })
        .detach();
    })
}

/// A file that Antigravity made in a conversation, to show the folder of them: the first by name of those beside its
/// records, which are in directories of their own.
fn artifact_of(session: &Session) -> Option<PathBuf> {
    if session.agent != "antigravity" {
        return None;
    }
    let records = session
        .file
        .ancestors()
        .find(|path| path.ends_with(".system_generated"))?;
    fs::read_dir(records.parent()?)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .min()
}

/// The menu of a session.
fn row_menu(mut menu: PopupMenu, handed: &Handed) -> PopupMenu {
    let Handed {
        account,
        session,
        workbench,
        command,
        refused,
    } = handed.clone();
    let copy = |label: &'static str, text: String| {
        PopupMenuItem::new(tr(label)).on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        })
    };
    if let Some(command) = command {
        menu = menu.item(copy("Copy Resume Command", command));
    }
    if matches!(session.agent, "claude" | "codex") {
        for (label, chat) in [
            ("Resume in New Chat", true),
            ("Resume in New Terminal", false),
        ] {
            let (of, one) = (account.clone(), session.clone());
            menu = menu.item(entry(&workbench, label, move |this, window, cx| {
                this.resume_on(of.as_deref(), &one, chat, window, cx);
            }));
        }
    }
    let (of, one) = (account.clone(), session.clone());
    menu = menu.item(entry(
        &workbench,
        "Hand off to agent",
        move |this, window, cx| this.hand_off_session(of.as_deref(), &one, window, cx),
    ));
    // A session that is a row of a database has no log of its own.
    let log = session.file.is_file().then(|| session.file.clone());
    if let Some(log) = log.clone() {
        let opened = log.clone();
        menu = menu
            .item(entry(&workbench, "Open Log", move |this, window, cx| {
                this.open_file(&opened, None, window, cx);
            }))
            .item(
                PopupMenuItem::new(tr("Reveal Log")).on_click(move |_, _, cx| cx.reveal_path(&log)),
            );
    }
    if let Some(directory) = session.directory.clone().filter(|d| d.is_dir()) {
        menu = menu.item(
            PopupMenuItem::new(tr("Open Working Directory"))
                .on_click(move |_, _, cx| cx.open_with_system(&directory)),
        );
    }
    if let Some(artifact) = artifact_of(&session) {
        menu = menu.item(
            PopupMenuItem::new(tr("Reveal Artifacts Folder"))
                .on_click(move |_, _, cx| cx.reveal_path(&artifact)),
        );
    }
    menu = menu.separator();
    // A session that is a row of a database is read by the same name.
    menu = menu
        .item(copy_prompt("Copy first prompt", &session, false))
        .item(copy_prompt("Copy recent prompt", &session, true))
        .item(copy("Copy Session ID", session.id.clone()));
    if let Some(log) = log {
        menu = menu.item(copy("Copy Log Path", log.to_string_lossy().into_owned()));
    }
    menu = menu.separator();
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
        this.ask_session_deletion(account.clone(), session.clone(), window, cx);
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
                scope: Scope::default(),
                view: Shaped::default(),
                full: <(String, HashMap<String, Evidence>)>::default(),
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
        let places: Vec<Roots> = self
            .distinct_history()
            .into_iter()
            .map(|(_, r)| r)
            .collect();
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
                    let found = found.into_iter().map(|hit| {
                        let said = Evidence {
                            from_user: hit.from_user,
                            snippet: hit.snippet,
                        };
                        (hit.id, said)
                    });
                    past.full = (query.clone(), found.collect());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The sessions of the usual places and of each account, the latest first.
    pub(super) fn read_past(&self, cx: &Context<Self>) -> Task<Vec<Found>> {
        let places = self.distinct_history();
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
        let account = account
            .map(str::to_owned)
            .or_else(|| self.account_sharing_history(session.agent));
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
        let project = here.as_deref().and_then(|here| self.project_of(here));
        // A scope that means nothing here lists all.
        let scope = match past.scope {
            Scope::Project if project.is_none() => Scope::All,
            Scope::Workspace if here.is_none() => Scope::All,
            scope => scope,
        };
        let query = past.filter.read(cx).value().to_string();
        let mut agents: Vec<&'static str> =
            past.found.iter().flatten().map(|(_, s)| s.agent).collect();
        agents.sort_unstable();
        agents.dedup();
        let mut wanted = self.past_wanted(past, scope, here.as_deref(), &query);
        wanted.sort_by_key(|(_, (_, session))| {
            std::cmp::Reverse(match past.order {
                Order::Updated => session.modified,
                Order::Created => session.created,
            })
        });
        wanted.truncate(LISTED);
        let groups = grouped(wanted, past.view.group);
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
            .child(Self::past_scopes(
                scope,
                here.is_some(),
                project.is_some(),
                cx,
            ))
            .child(Self::past_orders(past, &agents, cx))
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

    /// The sessions of the scope that the view and the filter let through, with their projects.
    fn past_wanted<'a>(
        &'a self,
        past: &'a Past,
        scope: Scope,
        here: Option<&Path>,
        query: &str,
    ) -> Vec<(Option<&'a str>, &'a Found)> {
        let project = here.and_then(|here| self.project_of(here));
        // What runs in a task folder starts at its root.
        let root = here.map(|here| self.start_directory(here));
        past.found
            .iter()
            .flatten()
            .filter(|(_, session)| !past.view.hidden.contains(session.agent))
            .filter(|(_, session)| !(past.view.hide_empty && session.empty))
            .filter_map(|found| {
                let session = &found.1;
                let of = self.project_name(session);
                let within = match scope {
                    Scope::All => true,
                    Scope::Project => of == project,
                    Scope::Workspace => session
                        .directory
                        .as_ref()
                        .zip(root.as_deref())
                        .is_some_and(|(directory, root)| directory.starts_with(root)),
                };
                within.then_some((of, found))
            })
            .filter(|(project, (_, session))| {
                fits(session, *project, query)
                    || (past.full.0 == query
                        && past.full.1.contains_key(&session.id)
                        && within(session, *project, query))
            })
            .collect()
    }

    /// The choice of the directories that are looked at.
    fn past_scopes(scope: Scope, here: bool, project: bool, cx: &Context<Self>) -> Div {
        let choices = [
            (Scope::Workspace, "scope-workspace", "Workspace", here),
            (Scope::Project, "scope-project", "Project", project),
            (Scope::All, "scope-all", "All", here),
        ];
        let chips =
            choices
                .into_iter()
                .filter(|(.., offered)| *offered)
                .map(|(value, id, label, _)| {
                    Self::past_chip(id, label, scope == value, cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(past) = &mut this.past {
                                past.scope = value;
                                cx.notify();
                            }
                        },
                    ))
                });
        div().flex().flex_wrap().gap_1().px_2().children(chips)
    }

    fn past_chip(
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .when(on, |chip| chip.bg(cx.theme().sidebar_accent))
            .when(!on, |chip| chip.text_color(cx.theme().muted_foreground))
            .child(tr(label))
    }

    /// The name of the listed project that the session ran in.
    fn project_name(&self, session: &Session) -> Option<&str> {
        self.project_of(session.directory.as_deref()?)
    }

    /// The name of the listed project that holds `directory`.
    fn project_of(&self, directory: &Path) -> Option<&str> {
        let projects = self.sidebar.projects.iter();
        projects
            .filter_map(|project| {
                let holds = project.worktrees.iter();
                let longest = holds
                    .map(|w| {
                        let folder = project.task_folders.get(&w.path);
                        folder.map_or(&w.path, |folder| &folder.root)
                    })
                    .filter(|root| directory.starts_with(root))
                    .map(|root| root.as_os_str().len())
                    .max()?;
                Some((longest, project.repository.name.as_str()))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, name)| name)
    }

    /// What they are ordered by, and the menu of the view.
    fn past_orders(past: &Past, agents: &[&'static str], cx: &Context<Self>) -> Div {
        let orders = [
            ("order-updated", "Last updated", Order::Updated),
            ("order-created", "Created", Order::Created),
        ]
        .map(|(id, label, order)| {
            Self::past_chip(id, label, past.order == order, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(past) = &mut this.past {
                        past.order = order;
                        cx.notify();
                    }
                },
            ))
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_2()
            .text_xs()
            .children(orders)
            .child(div().flex_1())
            .child(Self::view_options(past.view.clone(), agents.to_vec(), cx))
    }

    /// Orca's "View options": the agents, the grouping, the empty sessions, and the way back to the usual.
    fn view_options(
        view: Shaped,
        agents: Vec<&'static str>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let changes = view.changes();
        let said = if changes == 0 {
            tr("View options").to_owned()
        } else {
            trf("View options ({} changed)", &[&changes.to_string()])
        };
        let trigger = Button::new("view-options")
            .debug_selector(|| "view-options".to_owned())
            .icon(IconName::ListFilter)
            .ghost()
            .xsmall()
            .when(changes > 0, |button| button.label(changes.to_string()))
            .tooltip(said);
        let workbench = cx.weak_entity();
        Popover::new("view-options-menu")
            .trigger(trigger)
            .content(move |_, _, cx| Self::view_list(&view, &agents, &workbench, cx))
    }

    /// What "View options" holds.
    fn view_list(
        view: &Shaped,
        agents: &[&'static str],
        workbench: &WeakEntity<Self>,
        cx: &App,
    ) -> Stateful<Div> {
        let (hover, muted) = (cx.theme().accent, cx.theme().muted_foreground);
        let row = |id: SharedString, checked: bool, label: String, change: Change| {
            let workbench = workbench.clone();
            let selector = id.clone();
            div()
                .id(id)
                .debug_selector(move || selector.to_string())
                .flex()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(move |row| row.bg(hover))
                .child(
                    div()
                        .w_3()
                        .flex_none()
                        .child(if checked { "\u{2713}" } else { "" }),
                )
                .child(label)
                .on_click(move |_, _, cx| {
                    let change = change.clone();
                    let _ = workbench.update(cx, |this, cx| {
                        if let Some(past) = &mut this.past {
                            change.apply(&mut past.view);
                            cx.notify();
                        }
                    });
                })
        };
        let heading = |label: &'static str| div().px_2().pt_1().text_color(muted).child(tr(label));
        let mut list = div()
            .id("view-options-list")
            .flex()
            .flex_col()
            .w(px(220.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .text_sm()
            .child(heading("Agents"))
            .child(row(
                "agents-all".into(),
                false,
                tr("Select all").to_owned(),
                Change::Agents(HashSet::new()),
            ))
            .child(row(
                "agents-none".into(),
                false,
                tr("Clear").to_owned(),
                Change::Agents(agents.iter().copied().collect()),
            ));
        for &agent in agents {
            list = list.child(row(
                SharedString::from(format!("agent-{agent}")),
                !view.hidden.contains(agent),
                agent_label(agent).to_owned(),
                Change::Agent(agent),
            ));
        }
        list = list.child(heading("Group"));
        for (id, label, group) in [
            ("group-project", "Project", Group::Project),
            ("group-folder", "Folder", Group::Folder),
            ("group-agent", "Agent", Group::Agent),
        ] {
            list = list.child(row(
                id.into(),
                view.group == group,
                tr(label).to_owned(),
                Change::Group(group),
            ));
        }
        list.child(row(
            "hide-empty".into(),
            view.hide_empty,
            tr("Hide empty sessions").to_owned(),
            Change::HideEmpty,
        ))
        .child(
            row(
                "reset-view".into(),
                false,
                tr("Reset view").to_owned(),
                Change::Reset,
            )
            .when(view.changes() == 0, |row| row.opacity(0.4)),
        )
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
        let reading = cx.background_spawn(async move {
            Details {
                turns: latest(conversation(agent, &read_from), &title),
                subagents: if agent == "claude" {
                    listed_subagents(&read_from)
                } else {
                    Vec::new()
                },
            }
        });
        cx.spawn(async move |this, cx| {
            let details = reading.await;
            let _ = this.update(cx, |this, cx| {
                let opened = this.past.as_mut().and_then(|past| past.opened.as_mut());
                if let Some((one, shown)) = opened
                    && *one == file
                {
                    *shown = Some(details);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The panes whose agent goes on with this session.
    pub(super) fn panes_of_session(&self, session: &Session) -> Vec<Id> {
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

    /// Close the tabs and panes of a session; how many there were. A window beside the main one would go with its last
    /// terminals, so a shell is opened there first.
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
        if last && self.is_secondary() {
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
        let command = self.resume_command_of(account.as_deref(), session);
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
        let details = opened.map(|(_, details)| Self::details(details.as_ref(), cx));
        let handed = Handed {
            account: account.clone(),
            session: session.clone(),
            workbench: cx.weak_entity(),
            command,
            refused,
        };
        let why = why_found(session, past, cx);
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
            .children(why)
            .child(more)
            .children(details)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.resume_session(account.as_deref(), &resumed, window, cx);
            }))
            .context_menu(move |menu, _, _| row_menu(menu, &handed))
            .into_any_element()
    }

    fn resume_command_of(&self, account: Option<&str>, session: &Session) -> Option<String> {
        let key = account.map_or_else(
            || session.agent.to_owned(),
            |account| format!("{}:{account}", session.agent),
        );
        let launches = self.launches();
        let launch = launches.iter().find(|l| l.key.as_deref() == Some(&key))?;
        let program = launch.program.file_name()?.to_string_lossy();
        Some(resume_command(&program, &launch.environment, session))
    }

    /// The latest turns of a session and its sub-agents, under its row.
    fn details(details: Option<&Details>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let list = div()
            .debug_selector(|| "past-latest".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .pt_1()
            .text_xs();
        let Some(details) = details else {
            return list.child(div().text_color(muted).child(tr("Reading sessions…")));
        };
        let subagents = (!details.subagents.is_empty()).then(|| {
            let heading = trf("Subagents ({})", &[&details.subagents.len().to_string()]);
            let rows = details.subagents.iter().enumerate();
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::BOLD).child(heading))
                .children(rows.map(|(at, one)| Self::past_subagent(at, one, cx)))
        });
        if details.turns.is_empty() {
            let none = tr("No conversation preview available");
            return list
                .child(div().text_color(muted).child(none))
                .children(subagents);
        }
        list.children(details.turns.iter().map(|(from_user, text)| {
            let who = if *from_user { "You" } else { "Agent" };
            div()
                .flex()
                .flex_col()
                .child(div().text_color(muted).child(tr(who)))
                .child(div().line_clamp(4).child(text.clone()))
        }))
        .children(subagents)
    }

    fn past_subagent(at: usize, one: &ListedSubagent, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let dot = one.state.map(|state| {
            let color = match state {
                SubagentState::Working => cx.theme().primary,
                SubagentState::Completed => cx.theme().success,
                SubagentState::Failed => cx.theme().danger,
            };
            div().size(px(6.)).flex_none().rounded_full().bg(color)
        });
        let file = one.file.clone();
        let view = Button::new(("view-log", at))
            .icon(IconName::FileText)
            .ghost()
            .xsmall()
            .tooltip(tr("View Log"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_file(&file, None, window, cx);
            }));
        let messages = trf("{} messages", &[&one.messages.to_string()]);
        let kind = (!one.kind.is_empty()).then(|| format!("{} · ", one.kind));
        div()
            .debug_selector(move || format!("subagent-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .children(dot)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(one.title.clone()))
                    .child(
                        div()
                            .truncate()
                            .text_color(muted)
                            .child(format!("{}{messages}", kind.unwrap_or_default())),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("view-log-{at}"))
                    .child(view),
            )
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
            branch: Some("cart-fix".to_owned()),
            model: Some("opus".to_owned()),
            empty: false,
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
        assert!(fits(&session, None, "cart-fix"));
        assert!(fits(&session, None, "opus"));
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
    fn the_resume_command_goes_to_the_directory_and_quotes_what_is_typed() {
        let session = Session {
            agent: "codex",
            id: "a b".to_owned(),
            directory: Some(PathBuf::from("/tmp/it's")),
            title: String::new(),
            modified: 0,
            created: 0,
            file: PathBuf::new(),
            text: String::new(),
            preview: String::new(),
            branch: None,
            model: None,
            empty: false,
        };
        let home = [("CODEX_HOME".to_owned(), "/h".to_owned())];
        assert_eq!(
            super::resume_command("codex", &home, &session),
            "cd '/tmp/it'\\''s' && CODEX_HOME='/h' codex resume 'a b'"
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

    #[test]
    fn the_first_and_the_recent_prompt_are_what_the_user_said() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-prompts-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("directory");
        let file = directory.join("s.jsonl");
        let said = concat!(
            r#"{"type":"user","message":{"content":"one"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":"first"}}"#,
            "\n",
            r#"{"type":"user","message":{"content":"two"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":"second"}}"#,
            "\n",
        );
        std::fs::write(&file, said).expect("write");
        let prompt = |last| super::prompt_of("claude", &file, last);
        assert_eq!(prompt(false).as_deref(), Some("one"));
        assert_eq!(prompt(true).as_deref(), Some("two"));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_snippet_marks_the_words_as_they_were_written() {
        let words = ["cookie".to_owned(), "é".to_owned()];
        let text = "Baked a COOKIE, then É and a cookie";
        let found: Vec<&str> = super::marks(text, &words)
            .into_iter()
            .map(|mark| &text[mark])
            .collect();
        assert_eq!(found, ["COOKIE", "É", "cookie"]);
        assert_eq!(
            super::trimmed("We talked at length about the Cookie", &words),
            "\u{2026}about the Cookie"
        );
        assert_eq!(super::trimmed("A Cookie", &words), "A Cookie");
    }

    #[test]
    fn the_folder_of_artifacts_is_shown_by_the_first_file_in_it() {
        let root = std::env::temp_dir().join(format!("orcxide-artifacts-{}", std::process::id()));
        let logs = root.join("brain/c1/.system_generated/logs");
        std::fs::create_dir_all(&logs).expect("directory");
        let mut session = super::Session {
            agent: "antigravity",
            id: "c1".to_owned(),
            directory: None,
            title: String::new(),
            modified: 0,
            created: 0,
            file: logs.join("transcript.jsonl"),
            text: String::new(),
            preview: String::new(),
            branch: None,
            model: None,
            empty: false,
        };
        assert_eq!(super::artifact_of(&session), None);
        for name in [".hidden", "walkthrough.md", "plan.md"] {
            std::fs::write(root.join("brain/c1").join(name), "x").expect("write");
        }
        assert_eq!(
            super::artifact_of(&session),
            Some(root.join("brain/c1/plan.md"))
        );
        session.agent = "claude";
        assert_eq!(super::artifact_of(&session), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
