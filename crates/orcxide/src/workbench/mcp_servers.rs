// The list, the choice of agents and workspaces, adding and removing, and their words follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/mcp-servers/McpServersPane.tsx
//   src/renderer/src/components/settings/mcp-servers/McpServerRows.tsx
//   src/renderer/src/components/settings/mcp-servers/McpServerPage.tsx
//   src/renderer/src/components/settings/mcp-servers/McpServerAgentsGroup.tsx
//   src/renderer/src/components/settings/mcp-servers/McpServerWorkspacesGroup.tsx
//   src/renderer/src/components/settings/mcp-servers/McpCustomServerStep.tsx
//   src/renderer/src/components/settings/mcp-servers/mcp-server-words.ts
// The check of a connection and its words, at commit 482c3f763:
//   src/main/mcp-servers/mcp-host-list-health-checks.ts
// The catalog in "Add a server", and moving a server of an agent here, at commit ff0a65441:
//   src/renderer/src/components/settings/mcp-servers/McpServersCatalog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The MCP servers in the settings: those orcxide hands to the agents it starts, and those the agents have
//! configured, which are only read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use super::Id;
use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::mcp_add::Form;
use super::mcp_keys::{Fields, Signing};
use super::mcp_launch::Launch;
use super::settings::Section;
use super::settings::{managed, read_document, save_document};
use crate::bot_tool_oauth::Status;
use crate::bot_tools;
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::mcp::{self, Connection, McpServer};
use crate::mcp_agents::{self, Discovered};
use crate::mcp_move;

const KEY: &str = "agents.mcp_servers";
/// The agents that can be handed servers.
const AGENTS: [&str; 2] = ["claude", "codex"];

#[derive(Default)]
pub(super) struct Servers {
    /// What the agents have configured for the user, as it was last read.
    pub(super) found: Vec<Discovered>,
    pub(super) form: Option<Form>,
    /// The one whose agents and workspaces are shown.
    opened: Option<String>,
    /// What the checks of the connections found; `None` while one is under way.
    checked: BTreeMap<String, Option<Connection>>,
    /// The tools that each told when it was last checked.
    tools: BTreeMap<String, Vec<String>>,
    pub(super) said: Option<SharedString>,
    /// What came of the last change or restart.
    note: Option<SharedString>,
    pub(super) fields: Option<Fields>,
    pub(super) launch: Option<Launch>,
    pub(super) signing: Option<Signing>,
    /// The `curl` that addresses are asked with; `curl` itself without one.
    pub(super) curl: Option<Vec<String>>,
    /// The idle chats that were started before the last change, for "Restart".
    stale: Vec<Id>,
}

impl Servers {
    pub(super) fn say(&mut self, said: String) {
        self.said = Some(said.into());
    }

    /// What was found of the server says nothing of what it is now.
    pub(super) fn changed(&mut self, name: &str) {
        self.checked.remove(name);
        self.tools.remove(name);
        self.said = None;
    }

    /// The details that were open stay open under the new name.
    pub(super) fn renamed(&mut self, old: &str, new: &str) {
        if self.opened.as_deref() == Some(old) {
            self.opened = Some(new.to_owned());
        }
    }
}

fn list_of(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    let agents = document.entry("agents").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    agents
        .as_table_mut()
        .ok_or_else(|| trf("{} is not a table", &["agents"]))?
        .entry("mcp_servers")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| trf("{} is not a table", &[KEY]))
}

fn texts<'a>(values: impl IntoIterator<Item = &'a str>) -> Array {
    values.into_iter().collect()
}

/// The keys of `server` in `table`; what is not set is left out.
fn fill(table: &mut Table, server: &McpServer) {
    let mut put = |key: &str, new: Option<Item>| match new {
        Some(new) => {
            table.insert(key, new);
        }
        None => {
            table.remove(key);
        }
    };
    let list = |values: &[String]| {
        (!values.is_empty()).then(|| value(texts(values.iter().map(String::as_str))))
    };
    put("name", Some(value(&server.name)));
    put("command", server.command.as_ref().map(value));
    put("args", list(&server.args));
    put("url", server.url.as_ref().map(value));
    put("env_vars", list(&server.env_vars));
    put("agents", list(&server.agents));
    let directories = server.directories.iter().map(|d| d.to_string_lossy());
    let directories: Vec<String> = directories.map(Into::into).collect();
    put("directories", list(&directories));
    let except = server
        .except_directories
        .iter()
        .map(|d| d.to_string_lossy());
    let except: Vec<String> = except.map(Into::into).collect();
    put("except_directories", list(&except));
    put("shared_process", server.shared_process.then(|| value(true)));
    put(
        "only_directories",
        server.only_directories.then(|| value(true)),
    );
    put("off", server.off.then(|| value(true)));
}

/// Give the server `name` what `new` says, or add it; without `new`, take it out. The rest of the file stays.
fn store(file: &Path, name: &str, new: Option<&McpServer>) -> Result<(), String> {
    let mut document = read_document(file)?;
    let list = list_of(&mut document)?;
    let at = list
        .iter()
        .position(|t| t.get("name").and_then(Item::as_str) == Some(name));
    match (at, new) {
        (Some(at), Some(new)) => {
            if let Some(table) = list.get_mut(at) {
                fill(table, new);
            }
        }
        (Some(at), None) => {
            list.remove(at);
        }
        (None, Some(new)) => {
            let mut table = Table::new();
            fill(&mut table, new);
            list.push(table);
        }
        (None, None) => {}
    }
    save_document(file, &document)
}

/// The `.claude.json` of Claude Code, which it keeps in a configuration directory of its own when it has one.
fn claude_file(roots: &orcxide_core::Roots) -> PathBuf {
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
        roots.claude.join(".claude.json")
    } else {
        roots.claude.with_file_name(".claude.json")
    }
}

/// Who gets it, in words.
fn whose(chosen: &[String], all: &'static str) -> String {
    if chosen.is_empty() {
        tr(all).to_owned()
    } else {
        trf("Only {}", &[&chosen.join(", ")])
    }
}

/// Which repositories and folders get it, in words.
fn workspaces_of(server: &McpServer, places: &[(PathBuf, String)]) -> String {
    let named = |taken: bool| -> Vec<&str> {
        places
            .iter()
            .filter(|(place, _)| server.takes(place) == taken)
            .map(|(_, name)| name.as_str())
            .collect()
    };
    if server.takes_later() {
        let off = named(false);
        if off.is_empty() {
            tr("All workspaces").to_owned()
        } else {
            trf("All but {}", &[&off.join(", ")])
        }
    } else {
        // One that was chosen and left the list is named by its path.
        let left = server.directories.iter();
        let left = left.filter(|d| !places.iter().any(|(place, _)| place == *d));
        let left: Vec<String> = left.map(|d| d.display().to_string()).collect();
        let mut on = named(true);
        on.extend(left.iter().map(String::as_str));
        if on.is_empty() {
            tr("No workspaces").to_owned()
        } else {
            trf("Only {}", &[&on.join(", ")])
        }
    }
}

/// `server` with `agent` given it, or no more.
fn switched(server: &McpServer, agent: &str) -> McpServer {
    let chosen: Vec<String> = AGENTS
        .into_iter()
        .filter(|one| server.is_for(one) != (*one == agent))
        .map(str::to_owned)
        .collect();
    let mut changed = server.clone();
    changed.off = chosen.is_empty();
    changed.agents = if chosen.len() == AGENTS.len() {
        Vec::new()
    } else {
        chosen
    };
    changed
}

/// Which agents get it, in words.
fn agents_of(server: &McpServer) -> String {
    if server.off {
        tr("No agents").to_owned()
    } else {
        whose(&server.agents, "All agents")
    }
}

/// Where it is reached, without what can hold a secret.
pub(super) fn reached(server: &McpServer) -> String {
    server.url.as_deref().map_or_else(
        || server.command.clone().unwrap_or_default(),
        mcp::without_secrets,
    )
}

/// The status of a server's row, in Orca's words.
pub(super) fn status(server: &McpServer, found: Option<Connection>) -> String {
    let host = || {
        let url = server.url.as_deref().map_or_default(mcp::without_secrets);
        let rest = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
        rest.split('/').next().unwrap_or_default().to_owned()
    };
    match found {
        None => tr("Checking…").to_owned(),
        Some(Connection::Connected) => tr("Connected").to_owned(),
        Some(Connection::NeedsSignIn) => tr("Needs sign-in").to_owned(),
        Some(Connection::CommandNotFound) => tr("Command not found on this computer").to_owned(),
        Some(Connection::CouldNotStart) => tr("Couldn’t start on this computer").to_owned(),
        Some(Connection::Unreachable) => trf("Can’t reach {}", &[&host()]),
    }
}

pub(super) fn chip(id: &'static str, at: usize, said: String, on: bool, cx: &App) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .when(on, |chip| {
            chip.bg(cx.theme().secondary)
                .font_weight(FontWeight::MEDIUM)
        })
        .child(said)
}

fn word(id: &'static str, at: usize, said: &'static str) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .px_1()
        .cursor_pointer()
        .child(tr(said))
}

impl Workbench {
    /// Read what the agents have configured, for the workspace that is shown.
    pub(super) fn read_mcp(&mut self) {
        let Some(roots) = &self.session_roots else {
            return;
        };
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|_| !cfg!(test));
        let places = mcp_agents::Places {
            roots,
            claude_file: claude_file(roots),
            config_home: config.map(PathBuf::from),
        };
        self.settings.mcp.found = mcp_agents::discover(&places);
    }

    /// The page is shown: read what the agents have, and check the servers of orcxide, as Orca does.
    pub(super) fn open_mcp_page(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.read_mcp();
        self.read_plugin_servers();
        let servers = self.agents.mcp_servers.iter();
        let on: Vec<McpServer> = servers.filter(|server| !server.off).cloned().collect();
        for server in on {
            self.check_server(server, false, window, cx);
        }
    }

    /// Bring the servers of plugins up to what is enabled now.
    pub(super) fn read_plugin_servers(&mut self) {
        let Some(home) = self.mcp_home().filter(|_| self.agents.plugin_servers) else {
            return;
        };
        let servers = &mut self.agents.mcp_servers;
        servers.retain(|server| server.plugin.is_none());
        match crate::mcp_plugins::sync(&home, servers) {
            Ok(added) => servers.extend(added),
            Err(error) => self.settings.mcp.say(error),
        }
    }

    /// The `curl` command for the addresses of servers.
    pub(super) fn mcp_curl(&self) -> Vec<String> {
        // A test asks no address unless it says with what.
        let usual = if cfg!(test) { "false" } else { "curl" };
        let curl = self.settings.mcp.curl.clone();
        curl.unwrap_or_else(|| vec![usual.to_owned()])
    }

    /// One server was added: see at once whether it wants a sign-in, and start it then.
    pub(super) fn follow_added(
        &mut self,
        server: McpServer,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if server.url.is_some() {
            self.check_server(server, true, window, cx);
        }
    }

    /// The servers that the agents have configured for the user and for the workspace at `directory`.
    pub(super) fn agent_servers(&self, directory: &std::path::Path) -> Vec<mcp::Found> {
        let Some(roots) = &self.session_roots else {
            return Vec::new();
        };
        let claude_file = claude_file(roots);
        mcp::configured(roots, &claude_file, directory)
    }

    /// Change one server in the file and in what is started from now on. Says whether it is done.
    pub(super) fn put_server(
        &mut self,
        name: &str,
        new: Option<&McpServer>,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        self.settings.mcp.changed(name);
        let Some(files) = self.settings_files() else {
            return false;
        };
        let done = if managed(&files.managed, KEY) {
            Err(tr("Fixed by the administrator").to_owned())
        } else {
            match (new, self.mcp_home()) {
                // Only who gets it is the user's to say of one that a plugin added.
                (Some(new), Some(home)) if new.plugin.is_some() => {
                    crate::mcp_plugins::keep(&home, new)
                }
                _ => store(&files.user, name, new),
            }
            .and_then(|()| Config::load_from(Some(&files.user), &files.managed))
        };
        match done {
            Ok(config) => {
                self.agents.mcp_servers = config.agents.mcp_servers;
                self.agents.mcp_home = config.agents.mcp_home;
                self.settings.mcp.said = None;
                self.settings.mcp.note = Some(tr("Applies to new sessions").into());
                self.note_stale_chats(cx);
                true
            }
            Err(error) => {
                self.settings.mcp.said = Some(error.into());
                false
            }
        }
    }

    /// Remember the chats that can be started again to get what was changed.
    pub(super) fn note_stale_chats(&mut self, cx: &App) {
        self.settings.mcp.stale = self.restartable(cx);
    }

    fn restart_idle_button(&self, cx: &Context<Self>) -> Option<Div> {
        let count = self.settings.mcp.stale.len();
        let said = (count > 0).then(|| trf("Restart {} idle sessions", &[&count.to_string()]))?;
        let restart = button("mcp-restart", said, false, cx)
            .debug_selector(|| "mcp-restart".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                let panes = std::mem::take(&mut this.settings.mcp.stale);
                this.restart_chats(&panes, window, cx);
                let said = trf("Restarted {} sessions", &[&panes.len().to_string()]);
                this.settings.mcp.note = Some(said.into());
                cx.notify();
            }));
        Some(div().flex().child(restart))
    }

    /// Start or reach a server and say in its row what came of it; with `sign_in`, start the sign-in that it
    /// turns out to want.
    pub(super) fn check_server(
        &mut self,
        server: McpServer,
        sign_in: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let name = server.name.clone();
        if self.settings.mcp.checked.get(&name) == Some(&None) {
            return;
        }
        self.settings.mcp.checked.insert(name.clone(), None);
        let directory = self.workspace().path.clone();
        let asked = server.clone();
        let (server, headers) = self.mcp_checked(server);
        let curl = self.mcp_curl();
        let found = cx.background_spawn(async move {
            let curl: Vec<&str> = curl.iter().map(String::as_str).collect();
            mcp::list_tools(&server, &headers, directory.as_deref(), &curl)
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let status = found.as_ref().err().copied();
                if status == Some(Connection::NeedsSignIn) {
                    this.find_mcp_sign_in(asked, sign_in, window, cx);
                }
                let status = status.unwrap_or(Connection::Connected);
                this.settings.mcp.checked.insert(name.clone(), Some(status));
                if let Ok(tools) = found {
                    this.settings.mcp.tools.insert(name, tools);
                } else {
                    this.settings.mcp.tools.remove(&name);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Show the details of the server named `name` on the page of the servers.
    pub(super) fn show_server(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.section != Section::McpServers {
            self.settings.section = Section::McpServers;
            self.open_mcp_page(window, cx);
        }
        self.open_mcp_details(name, window, cx);
    }

    /// Show the details of the server named `name`.
    pub(super) fn open_mcp_details(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.mcp.said = None;
        self.settings.mcp.opened = Some(name.to_owned());
        self.settings.mcp.fields = Some(Self::mcp_fields(name, window, cx));
        self.settings.mcp.launch = Some(Self::mcp_launch(name, window, cx));
        let server = self.agents.mcp_servers.iter().find(|s| s.name == name);
        if let Some(server) = server.cloned() {
            self.fill_launch(&server, window, cx);
        }
        cx.notify();
    }

    /// Add one, under a name that is not taken.
    pub(super) fn add_server(&mut self, server: &McpServer, cx: &mut Context<Self>) -> bool {
        // A name that a plugin's server has is free: that one is given another.
        let taken = self
            .agents
            .mcp_servers
            .iter()
            .any(|s| s.name == server.name && s.plugin.is_none());
        let wrong = if taken {
            Some(trf(
                "A server named {} already exists. Choose another name.",
                &[&server.name],
            ))
        } else {
            server.check().err()
        };
        if let Some(wrong) = wrong {
            self.settings.mcp.said = Some(wrong.into());
            cx.notify();
            return false;
        }
        self.put_server(&server.name, Some(server), cx)
    }

    pub(super) fn ask_to_remove_server(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.agents.mcp_servers.iter().find(|s| s.name == name) else {
            return;
        };
        let mut lines = vec![
            Line::Text(tr("New sessions won’t have it.").to_owned()),
            Line::Warning(reached(server)),
            Line::Item(agents_of(server)),
        ];
        if self.mcp_keeps(&name) {
            let kept = tr("Its saved values and sign-in are deleted.");
            lines.push(Line::Warning(kept.to_owned()));
        }
        let title = trf("Remove {}?", &[&name]);
        let remove = Choice::new(
            "confirm-remove-server",
            "Remove server",
            true,
            move |this, _, cx| {
                if this.put_server(&name, None, cx) {
                    this.forget_mcp(&name, cx);
                }
            },
        );
        let asked = Confirmation::new(title, lines, vec![remove], 0, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// The section of the settings: the servers that have `sought`.
    pub(super) fn mcp_card(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let matches =
            |server: &McpServer| sought.is_empty() || server.name.to_lowercase().contains(sought);
        let servers = &self.agents.mcp_servers;
        // The user's first, so the rows are numbered through.
        let (mine, added): (Vec<&McpServer>, Vec<&McpServer>) = servers
            .iter()
            .filter(|server| matches(server))
            .partition(|server| server.plugin.is_none());
        let rows = |servers: &[&McpServer], first: usize| -> Vec<Div> {
            let servers = servers.iter().enumerate();
            servers
                .map(|(at, server)| self.own_server_row(first + at, server, cx))
                .collect()
        };
        let own = rows(&mine, 0);
        let added = rows(&added, mine.len());
        let theirs: Vec<Div> = self
            .settings
            .mcp
            .found
            .iter()
            .filter(|found| matches(&found.server))
            .enumerate()
            .map(|(at, found)| self.found_server_row(at, found, cx))
            .collect();
        if own.is_empty()
            && added.is_empty()
            && theirs.is_empty()
            && !tr("MCP Servers").to_lowercase().contains(sought)
        {
            return None;
        }
        let card = |rows: Vec<Div>| {
            div()
                .flex()
                .flex_col()
                .rounded_xl()
                .border_1()
                .border_color(cx.theme().border)
                .children(rows)
        };
        let add = button("mcp-add", tr("Add a server"), false, cx)
            .debug_selector(|| "mcp-add".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.open_mcp_form(window, cx)));
        let empty = servers
            .iter()
            .all(|server| server.plugin.is_some())
            .then(|| div().p_4().child(tr("No MCP servers")));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tr("Your MCP servers")),
                        )
                        .child(add),
                )
                .children(
                    self.settings
                        .mcp
                        .said
                        .clone()
                        .filter(|_| self.settings.mcp.form.is_none()),
                )
                .children(self.settings.mcp.note.clone())
                .children(self.restart_idle_button(cx))
                .child(card(own).children(empty))
                .children((!added.is_empty()).then(|| {
                    let heading = div().font_weight(FontWeight::SEMIBOLD);
                    heading.pt_2().child(tr("From plugins"))
                }))
                .children(
                    (!added.is_empty())
                        .then(|| card(added).debug_selector(|| "mcp-from-plugins".to_owned())),
                )
                .children((!theirs.is_empty()).then(|| self.found_heading(cx)))
                .children((!theirs.is_empty()).then(|| card(theirs))),
        )
    }

    fn own_server_row(&self, at: usize, server: &McpServer, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let opened = self.settings.mcp.opened.as_ref() == Some(&server.name);
        let (shown, removed) = (server.name.clone(), server.name.clone());
        let checked = server.clone();
        let found = self.settings.mcp.checked.get(&server.name).map(|found| {
            div()
                .debug_selector(move || format!("mcp-status-{at}"))
                .child(status(server, *found))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(server.name.clone())
                            .child(
                                div().truncate().text_color(muted).child(
                                    server.plugin.as_ref().map_or_else(
                                        || reached(server),
                                        |mark| mark.plugin.clone(),
                                    ),
                                ),
                            )
                            .child(div().truncate().text_color(muted).child(format!(
                                "{} · {}",
                                agents_of(server),
                                workspaces_of(server, &self.mcp_places())
                            ))),
                    )
                    .children(found)
                    .children(self.row_action(at, server, cx))
                    .child(
                        word("mcp-check", at, "Check connection").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.check_server(checked.clone(), false, window, cx);
                            },
                        )),
                    )
                    .child(
                        word("mcp-details", at, "View details").on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.settings.mcp.opened.as_ref() == Some(&shown) {
                                    this.settings.mcp.opened = None;
                                    cx.notify();
                                } else {
                                    this.open_mcp_details(&shown, window, cx);
                                }
                            },
                        )),
                    )
                    .children(server.plugin.is_none().then(|| {
                        word("mcp-remove", at, "Remove").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.ask_to_remove_server(removed.clone(), window, cx);
                            },
                        ))
                    })),
            )
            .children(opened.then(|| self.server_choices(server, cx)))
    }

    /// The repositories and folders that can be chosen, with their names: a choice holds for every worktree of a
    /// repository, so none of those is listed.
    fn mcp_places(&self) -> Vec<(PathBuf, String)> {
        let projects = self.sidebar.projects.iter();
        projects
            .flat_map(|project| {
                let own = (
                    project.repository.path.clone(),
                    project.repository.name.clone(),
                );
                let links = project.worktrees.iter().skip(1);
                let links = links
                    .filter(|_| project.repository.folder)
                    .map(|workspace| {
                        let name = workspace.path.file_name().unwrap_or_default();
                        (workspace.path.clone(), name.to_string_lossy().into_owned())
                    });
                std::iter::once(own).chain(links)
            })
            .collect()
    }

    pub(super) fn mcp_needs_sign_in(&self, name: &str) -> bool {
        self.settings.mcp.checked.get(name) == Some(&Some(Connection::NeedsSignIn))
    }

    /// What a row offers for a server that cannot be used as it is: its sign-in, or a key that it lacks.
    pub(super) fn row_action(
        &self,
        at: usize,
        server: &McpServer,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let signed = self
            .mcp_home_of(&server.name)
            .and_then(|home| bot_tools::sign_ins(&home).get(&server.name).copied());
        let needs =
            self.settings.mcp.checked.get(&server.name) == Some(&Some(Connection::NeedsSignIn));
        let server = server.clone();
        let act = match signed {
            Some(Status::SignedOut | Status::Lost) => word("mcp-row-sign-in", at, "Sign in")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.sign_in_server(&server, window, cx);
                })),
            // It refuses what it is asked with, and has no sign-in: it wants a key in a header.
            None if needs && server.url.is_some() && server.plugin.is_none() => {
                word("mcp-row-key", at, "Enter key").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.show_server(&server.name, window, cx);
                        if let Some(fields) = &this.settings.mcp.fields {
                            fields.name.update(cx, |name, cx| name.focus(window, cx));
                        }
                    },
                ))
            }
            _ => return None,
        };
        Some(div().child(act))
    }

    /// Which agents get it, and in which workspaces.
    fn server_choices(&self, server: &McpServer, cx: &Context<Self>) -> Div {
        let agent_chips = AGENTS.into_iter().enumerate().map(|(at, agent)| {
            let changed = switched(server, agent);
            let on = server.is_for(agent);
            chip("mcp-agent", at, agent.to_owned(), on, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.put_server(&changed.name, Some(&changed), cx);
                },
            ))
        });
        let off = AGENTS.into_iter().any(|agent| server.is_for(agent));
        let all = McpServer {
            off,
            agents: Vec::new(),
            ..server.clone()
        };
        let said = if off { "Turn all off" } else { "Turn all on" };
        let turn = word("mcp-turn", 0, said).on_click(cx.listener(move |this, _, _, cx| {
            this.put_server(&all.name, Some(&all), cx);
        }));
        // Every repository and folder of the list, and those that were chosen and left it.
        let mut places = self.mcp_places();
        for left in server.directories.iter().chain(&server.except_directories) {
            if !places.iter().any(|(place, _)| place == left) {
                places.push((left.clone(), left.display().to_string()));
            }
        }
        let known: Vec<PathBuf> = places.iter().map(|(place, _)| place.clone()).collect();
        let workspace_chips = places.into_iter().enumerate().map(|(at, (place, name))| {
            let on = server.takes(&place);
            let changed = server.with_place(&place, !on);
            chip("mcp-workspace", at, name, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.put_server(&changed.name, Some(&changed), cx);
            }))
        });
        let later = server.takes_later();
        let changed = server.with_later(&known, !later);
        let said = tr("Workspaces added later").to_owned();
        let later_chip =
            chip("mcp-later", 0, said, later, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.put_server(&changed.name, Some(&changed), cx);
            }));
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(if server.plugin.is_some() {
                let said = div().text_color(cx.theme().muted_foreground);
                let line = server.command.as_ref().map_or_else(
                    || reached(server),
                    |command| {
                        let words = std::iter::once(command).chain(&server.args);
                        words.cloned().collect::<Vec<_>>().join(" ")
                    },
                );
                Some(said.child(line))
            } else {
                self.mcp_launch_group(server, cx)
            })
            .children(Self::shared_process_row(server, cx))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(heading("Agents"))
                    .child(turn),
            )
            .child(div().flex().flex_wrap().gap_1().children(agent_chips))
            .child(heading("Workspaces"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(workspace_chips)
                    .child(later_chip),
            )
            .children(self.keys_of(server, cx))
            .children(self.tools_of(server, cx))
    }

    /// Whether the agents share one process of a server that a command starts.
    fn shared_process_row(server: &McpServer, cx: &Context<Self>) -> Option<Div> {
        // What a plugin adds keeps how it is run.
        if server.command.is_none() || server.plugin.is_some() {
            return None;
        }
        let on = server.shared_process;
        let changed = McpServer {
            shared_process: !on,
            ..server.clone()
        };
        let title = tr("Share one process across agents");
        let switch = chip("mcp-shared", 0, title.to_owned(), on, cx).on_click(cx.listener(
            move |this, _, _, cx| {
                if this.put_server(&changed.name, Some(&changed), cx) {
                    let said = if on {
                        "{} runs once per session"
                    } else {
                        "{} shares one process"
                    };
                    this.settings.mcp.note = Some(trf(said, &[&changed.name]).into());
                }
            },
        ));
        let line = tr("Uses less memory. The server runs outside the workspace folder.");
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().flex().child(switch))
                .child(div().text_color(cx.theme().muted_foreground).child(line)),
        )
    }

    /// The tools that the server told at its last check.
    fn tools_of(&self, server: &McpServer, cx: &Context<Self>) -> Option<Div> {
        let tools = self.settings.mcp.tools.get(&server.name)?;
        let said = if tools.is_empty() {
            tr("No tools").to_owned()
        } else {
            tools.join(", ")
        };
        let heading = div().font_weight(FontWeight::MEDIUM).child(tr("Tools"));
        let list = div()
            .debug_selector(|| "mcp-tools".to_owned())
            .text_color(cx.theme().muted_foreground)
            .child(said);
        Some(div().flex().flex_col().child(heading).child(list))
    }

    /// The server as orcxide would keep it: on for the folders its copies were limited to and for the agents whose
    /// copies were on. `None` when one of those folders is no repository that is listed, so that it stays with its
    /// agent.
    fn taken_in(&self, found: &Discovered) -> Option<McpServer> {
        let mut server = found.server.clone();
        let places = self.mcp_places();
        let projects = found.projects();
        if !projects
            .iter()
            .all(|project| places.iter().any(|(place, _)| place == project))
        {
            return None;
        }
        server.directories = projects;
        let on: Vec<&str> = AGENTS
            .into_iter()
            .filter(|agent| !found.off_for(agent))
            .collect();
        server.off = on.is_empty();
        if on.len() == 1 {
            server.agents = on.into_iter().map(str::to_owned).collect();
        }
        Some(server)
    }

    /// Whether Move would take anything out: a server is moved only out of the agents that get those of orcxide.
    fn moves(found: &Discovered) -> bool {
        found
            .sources
            .iter()
            .any(|source| mcp_move::reached(source.agent))
    }

    /// Ask before servers are taken out of the agents' files, naming the files and what goes from them.
    pub(super) fn ask_to_move_servers(
        &mut self,
        moved: Vec<Discovered>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken = moved.iter().flat_map(|found| &found.sources);
        let taken: Vec<&mcp_agents::Source> =
            taken.filter(|s| mcp_move::reached(s.agent)).collect();
        let mut agents: Vec<&str> = taken.iter().map(|s| agent_label(s.agent)).collect();
        agents.sort_unstable();
        agents.dedup();
        let agents = agents.join(", ");
        let mut files: Vec<String> = taken.iter().map(|s| s.file.display().to_string()).collect();
        files.sort();
        files.dedup();
        let (title, said) = if let [one] = &moved[..] {
            (
                trf("Move {} to orcxide?", &[&one.server.name]),
                trf(
                    "Add this host’s server entry, and remove {}’s copy from its settings. The file is backed up first. Agents started outside orcxide no longer have it.",
                    &[&agents],
                ),
            )
        } else {
            (
                trf("Move {} servers to orcxide?", &[&moved.len().to_string()]),
                trf(
                    "Move one server at a time, stopping on failure. orcxide adds or reuses each server entry and removes the copies from the settings of {}. It backs up each file before editing it.",
                    &[&agents],
                ),
            )
        };
        let mut lines = vec![Line::Text(said)];
        lines.extend(files.into_iter().map(Line::Warning));
        lines.extend(moved.iter().map(|found| {
            let server = &found.server;
            Line::Item(format!("{} · {}", server.name, reached(server)))
        }));
        let go = Choice::new("confirm-move-server", "Move", true, move |this, _, cx| {
            for found in &moved {
                if !this.take_in_server(found, true, cx) {
                    break;
                }
            }
            this.read_mcp();
            cx.notify();
        });
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Add one of the agents to the servers of orcxide, with its values; with `moving`, take it out of the agents'
    /// files then, so that a failure never loses it. Says whether it is done.
    fn take_in_server(&mut self, found: &Discovered, moving: bool, cx: &mut Context<Self>) -> bool {
        let Some(server) = self.taken_in(found) else {
            return false;
        };
        // Read the copies before anything is changed.
        let copies: Result<Vec<mcp_move::Movable>, String> = found
            .sources
            .iter()
            .filter(|source| moving && mcp_move::reached(source.agent))
            .map(|source| mcp_move::movable(found, source))
            .collect();
        let mut copies = match copies {
            Ok(copies) => copies,
            Err(error) => {
                self.settings.mcp.say(error);
                return false;
            }
        };
        let had = self
            .agents
            .mcp_servers
            .iter()
            .find(|one| one.name == server.name && one.plugin.is_none());
        // One that is here already, with the same definition, serves as it is.
        let same = had.is_some_and(|had| {
            had.plugin.is_none()
                && (&had.command, &had.args, &had.url)
                    == (&server.command, &server.args, &server.url)
                && self.mcp_values(&server.name) == found.values
        });
        if !same {
            if !self.add_server(&server, cx) {
                return false;
            }
            self.keep_moved(&server, found.values.clone(), cx);
            if self.mcp_values(&server.name) != found.values {
                return false;
            }
        }
        while let Some(file) = copies.first().map(|copy| copy.file.clone()) {
            let (here, rest) = copies.into_iter().partition(|copy| copy.file == file);
            copies = rest;
            let here: Vec<mcp_move::Movable> = here;
            if let Err(error) = mcp_move::remove_entries(&here) {
                self.settings.mcp.say(error);
                return false;
            }
        }
        true
    }

    /// One that agents have configured: it can be moved or copied, and its files can be opened.
    fn found_server_row(&self, at: usize, found: &Discovered, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let have = self
            .agents
            .mcp_servers
            .iter()
            .any(|s| s.name == found.server.name && s.plugin.is_none());
        let agents = found.agents().into_iter().map(agent_label);
        let agents = agents.collect::<Vec<_>>().join(", ");
        let projects: Vec<String> = found
            .projects()
            .iter()
            .map(|p| {
                p.file_name()
                    .unwrap_or(p.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let line = if projects.is_empty() {
            agents
        } else {
            trf("{} · {} only", &[&agents, &projects.join(", ")])
        };
        let movable = self.taken_in(found).is_some();
        let moves = Self::moves(found);
        let (to_move, to_copy) = (found.clone(), found.clone());
        let mut files: Vec<PathBuf> = found.sources.iter().map(|s| s.file.clone()).collect();
        files.dedup();
        let opens = files.into_iter().enumerate().map(|(number, file)| {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let said = format!("{} {name}", tr("Open"));
            div()
                .id(("mcp-open", at * 100 + number))
                .px_1()
                .cursor_pointer()
                .child(said)
                .on_click(move |_, _, cx| cx.open_with_system(&file))
        });
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(found.server.name.clone())
                    .child(
                        div()
                            .truncate()
                            .text_color(muted)
                            .child(reached(&found.server)),
                    )
                    .child(div().truncate().text_color(muted).child(line)),
            )
            .children((movable && moves).then(|| {
                word("mcp-move", at, "Move to orcxide").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_to_move_servers(vec![to_move.clone()], window, cx);
                    },
                ))
            }))
            .children((movable && !have).then(|| {
                word("mcp-copy", at, "Copy to orcxide").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.take_in_server(&to_copy, false, cx);
                        cx.notify();
                    },
                ))
            }))
            .children(opens)
    }

    /// What heads the servers of the agents: how many there are, "Refresh" and "Move all".
    fn found_heading(&self, cx: &Context<Self>) -> Div {
        let found = &self.settings.mcp.found;
        let mut agents: Vec<&str> = found
            .iter()
            .flat_map(Discovered::agents)
            .map(agent_label)
            .collect();
        agents.sort_unstable();
        agents.dedup();
        let summary = trf(
            "Found {} servers in {}",
            &[&found.len().to_string(), &agents.join(", ")],
        );
        let movable: Vec<Discovered> = found
            .iter()
            .filter(|one| Self::moves(one) && self.taken_in(one).is_some())
            .cloned()
            .collect();
        let all = (movable.len() > 1).then(|| {
            word("mcp-move-all", 0, "Move all to orcxide").on_click(cx.listener(
                move |this, _, window, cx| {
                    this.ask_to_move_servers(movable.clone(), window, cx);
                },
            ))
        });
        let refresh =
            word("mcp-refresh", 0, "Refresh").on_click(cx.listener(|this, _, window, cx| {
                this.open_mcp_page(window, cx);
                cx.notify();
            }));
        div()
            .pt_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("In your agents")),
                    )
                    .child(div().text_color(cx.theme().muted_foreground).child(summary)),
            )
            .children(all)
            .child(refresh)
    }
}

/// The name of an agent as it is said.
fn agent_label(agent: &str) -> &str {
    match agent {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "gemini" => "Gemini CLI",
        "copilot" => "GitHub Copilot",
        "pi" => "Pi",
        "grok" => "Grok",
        "cursor" => "Cursor",
        "droid" => "Droid",
        "amp" => "Amp",
        "antigravity" => "Antigravity",
        "muse" => "Muse",
        "zcode" => "ZCode",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, McpServer, store, switched};

    #[test]
    fn agents_are_switched_one_by_one_down_to_none() {
        let all = McpServer::default();
        let codex = switched(&all, "claude");
        assert_eq!(codex.agents, ["codex"]);
        let none = switched(&codex, "codex");
        assert!(none.off && !none.is_for("codex") && !none.is_for("claude"));
        assert_eq!(switched(&none, "claude").agents, ["claude"]);
        assert_eq!(switched(&codex, "claude"), all);
    }

    #[test]
    fn one_server_is_changed_and_the_rest_of_the_file_stays() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpui-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let file = root.join("config.toml");
        std::fs::write(
            &file,
            "# mine\n[agents]\nhibernate_after_minutes = 5\n\n# web\n[[agents.mcp_servers]]\nname = \"web\"\nurl = \"https://host\"\n",
        )
        .expect("write");
        let server = McpServer {
            name: "web".to_owned(),
            url: Some("https://host".to_owned()),
            agents: vec!["codex".to_owned()],
            ..McpServer::default()
        };
        store(&file, "web", Some(&server)).expect("changed");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("# mine") && text.contains("# web"), "{text}");
        assert_eq!(
            Config::parse(&text).expect("valid").agents.mcp_servers,
            [server]
        );
        store(&file, "web", None).expect("removed");
        let text = std::fs::read_to_string(&file).expect("read");
        assert_eq!(Config::parse(&text).expect("valid").agents.mcp_servers, []);
        assert!(text.contains("hibernate_after_minutes = 5"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
