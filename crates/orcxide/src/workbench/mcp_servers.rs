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
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use super::Id;
use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::mcp_catalog::{APPS, App as Listed, Category};
use super::mcp_keys::{Fields, Signing};
use super::mcp_launch::Launch;
use super::settings::{managed, read_document, save_document};
use crate::config::Config;
use crate::i18n::{tr, trf};
use crate::mcp::{self, Connection, Found, McpServer};
use crate::mcp_move::{self, Movable};

const KEY: &str = "agents.mcp_servers";
/// The agents that can be handed servers.
const AGENTS: [&str; 2] = ["claude", "codex"];

#[derive(Default)]
pub(super) struct Servers {
    /// What the agents have configured, as it was last read.
    pub(super) found: Vec<Found>,
    pub(super) form: Option<Form>,
    /// The one whose agents and workspaces are shown.
    opened: Option<String>,
    /// What the checks of the connections found; `None` while one is under way.
    checked: BTreeMap<String, Option<Connection>>,
    /// The tools that each told when it was last checked.
    tools: BTreeMap<String, Vec<String>>,
    pub(super) said: Option<SharedString>,
    pub(super) fields: Option<Fields>,
    pub(super) launch: Option<Launch>,
    pub(super) signing: Option<Signing>,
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

/// The dialog that adds a server.
pub(super) struct Form {
    pub(super) name: Entity<InputState>,
    pub(super) pasted: Entity<TextareaState>,
    /// The group of the catalog that is listed; all of them without one.
    category: Option<Category>,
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
fn reached(server: &McpServer) -> String {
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

fn chip(id: &'static str, at: usize, said: String, on: bool, cx: &App) -> Stateful<Div> {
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
        let directory = self.workspace().path.clone().unwrap_or_default();
        self.settings.mcp.found = self.agent_servers(&directory);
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
            store(&files.user, name, new)
                .and_then(|()| Config::load_from(Some(&files.user), &files.managed))
        };
        match done {
            Ok(config) => {
                self.agents.mcp_servers = config.agents.mcp_servers;
                self.agents.mcp_home = config.agents.mcp_home;
                self.settings.mcp.said = None;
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
                cx.notify();
            }));
        Some(div().flex().child(restart))
    }

    /// Start or reach a server, only when asked to, and say in its row what came of it.
    fn check_server(&mut self, server: McpServer, window: &Window, cx: &mut Context<Self>) {
        let name = server.name.clone();
        if self.settings.mcp.checked.get(&name) == Some(&None) {
            return;
        }
        self.settings.mcp.checked.insert(name.clone(), None);
        let directory = self.workspace().path.clone();
        let asked = server.clone();
        let (server, headers) = self.mcp_checked(server);
        let found = cx.background_spawn(async move {
            mcp::list_tools(&server, &headers, directory.as_deref(), &["curl"])
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let status = found.as_ref().err().copied();
                if status == Some(Connection::NeedsSignIn) {
                    this.find_mcp_sign_in(asked, window, cx);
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
    fn add_server(&mut self, server: &McpServer, cx: &mut Context<Self>) -> bool {
        let taken = self
            .agents
            .mcp_servers
            .iter()
            .any(|s| s.name == server.name);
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

    pub(super) fn open_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx));
        let pasted = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        self.settings.mcp.said = None;
        let category = None;
        self.settings.mcp.form = Some(Form {
            name,
            pasted,
            category,
        });
        self.focus_mcp_form(window, cx);
        cx.notify();
    }

    /// Give the keys to the dialog, when it is open.
    pub(super) fn focus_mcp_form(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(form) = &self.settings.mcp.form else {
            return false;
        };
        form.pasted
            .update(cx, |pasted, cx| pasted.focus(window, cx));
        true
    }

    #[cfg(test)]
    pub(super) fn close_mcp_form_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_mcp_form(window, cx);
    }

    fn close_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.mcp.form = None;
        self.settings.mcp.said = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    pub(super) fn save_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.settings.mcp.form else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_owned();
        match mcp::pasted(&form.pasted.read(cx).value()) {
            Ok(mut server) => {
                if !name.is_empty() {
                    server.name = name;
                }
                if self.add_server(&server, cx) {
                    self.close_mcp_form(window, cx);
                }
            }
            Err(error) => {
                self.settings.mcp.said = Some(error.into());
                cx.notify();
            }
        }
    }

    /// Add one of the catalog; one whose address is only the usual one is put in the fields to be looked at.
    fn add_listed(&mut self, app: &Listed, window: &mut Window, cx: &mut Context<Self>) {
        if app.fills {
            if let Some(form) = &self.settings.mcp.form {
                let (name, pasted) = (form.name.clone(), form.pasted.clone());
                name.update(cx, |name, cx| name.set_value(app.id, window, cx));
                pasted.update(cx, |pasted, cx| {
                    pasted.set_value(app.url, window, cx);
                    pasted.focus(window, cx);
                });
            }
            return;
        }
        let server = McpServer {
            name: app.id.to_owned(),
            url: Some(app.url.to_owned()),
            ..McpServer::default()
        };
        if self.add_server(&server, cx) {
            self.close_mcp_form(window, cx);
        }
    }

    /// The catalog: chips that narrow it, and a row for each server.
    fn mcp_catalog(&self, chosen: Option<Category>, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let listed =
            std::iter::once(None).chain(Category::ALL.into_iter().filter_map(|category| {
                APPS.iter()
                    .any(|app| app.category == category)
                    .then_some(Some(category))
            }));
        let chips = listed.enumerate().map(|(at, category)| {
            let said = tr(category.map_or("All", Category::name)).to_owned();
            chip("mcp-category", at, said, category == chosen, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = &mut this.settings.mcp.form {
                        form.category = category;
                        cx.notify();
                    }
                },
            ))
        });
        let shown = APPS
            .iter()
            .filter(|app| chosen.is_none_or(|category| app.category == category));
        let rows = shown.map(|app| {
            let have = self
                .agents
                .mcp_servers
                .iter()
                .any(|server| server.name == app.id || server.url.as_deref() == Some(app.url));
            let add = div()
                .id(SharedString::from(format!("mcp-add-{}", app.id)))
                .debug_selector(move || format!("mcp-add-{}", app.id))
                .px_2()
                .cursor_pointer()
                .child(tr("Add"))
                .on_click(cx.listener(move |this, _, window, cx| this.add_listed(app, window, cx)));
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(app.name)
                        .child(div().truncate().text_color(muted).child(tr(app.line))),
                )
                .child(if have {
                    div()
                        .text_color(muted)
                        .child(tr("Added"))
                        .into_any_element()
                } else {
                    add.into_any_element()
                })
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().gap_1().children(chips))
            .child(
                div()
                    .id("mcp-catalog")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .children(rows),
            )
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

    /// The title of the dialog, and its content.
    pub(super) fn mcp_form_view(&self, cx: &Context<Self>) -> Option<(&'static str, AnyElement)> {
        let form = self.settings.mcp.form.as_ref()?;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_mcp_form(window, cx);
                }
            }))
            .child(self.mcp_catalog(form.category, cx))
            .child(heading("Custom server"))
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Paste a server URL, start command or config. Saved keys and sign-ins aren’t copied.",
            )))
            .child(heading("Name"))
            .child(Input::new(&form.name))
            .child(heading("Server URL, start command or config"))
            .child(Textarea::new(&form.pasted))
            .children(self.settings.mcp.said.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("mcp-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_mcp_form(window, cx)),
                    ))
                    .child(
                        button("mcp-save", tr("Add"), true, cx).on_click(cx.listener(
                            |this, _, window, cx| this.save_mcp_form(window, cx),
                        )),
                    ),
            );
        Some((tr("Add a server"), body.into_any_element()))
    }

    /// The section of the settings: the servers that have `sought`.
    pub(super) fn mcp_card(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let matches =
            |server: &McpServer| sought.is_empty() || server.name.to_lowercase().contains(sought);
        let servers = &self.agents.mcp_servers;
        let own: Vec<Div> = servers
            .iter()
            .filter(|server| matches(server))
            .enumerate()
            .map(|(at, server)| self.own_server_row(at, server, cx))
            .collect();
        let theirs: Vec<Div> = self
            .settings
            .mcp
            .found
            .iter()
            .filter(|found| matches(&found.server))
            .enumerate()
            .map(|(at, found)| self.found_server_row(at, found, cx))
            .collect();
        if own.is_empty() && theirs.is_empty() && !tr("MCP Servers").to_lowercase().contains(sought)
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
            .is_empty()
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
                .children(self.restart_idle_button(cx))
                .child(card(own).children(empty))
                .children((!theirs.is_empty()).then(|| {
                    div()
                        .pt_2()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("In your agents"))
                }))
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
                            .child(div().truncate().text_color(muted).child(reached(server)))
                            .child(div().truncate().text_color(muted).child(format!(
                                "{} · {}",
                                agents_of(server),
                                workspaces_of(server, &self.mcp_places())
                            ))),
                    )
                    .children(found)
                    .child(
                        word("mcp-check", at, "Check connection").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.check_server(checked.clone(), window, cx);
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
                    .child(word("mcp-remove", at, "Remove").on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.ask_to_remove_server(removed.clone(), window, cx);
                        },
                    ))),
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
            .children(self.mcp_launch_group(server, cx))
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

    /// The server of an agent that the row of `found` stands for, read whole.
    fn movable(&self, source: &str, name: &str) -> Result<Movable, String> {
        let roots = self.session_roots.as_ref();
        let roots = roots.ok_or_else(|| trf("there is no tool {}", &[name]))?;
        let directory = self.workspace().path.clone().unwrap_or_default();
        mcp_move::movable(roots, &claude_file(roots), &directory, source, name)
    }

    /// Ask before a server is taken out of an agent's file, naming the file and what goes from it.
    pub(super) fn ask_to_move_server(
        &mut self,
        source: &'static str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moved = match self.movable(source, name) {
            Ok(moved) => moved,
            Err(error) => {
                self.settings.mcp.say(error);
                cx.notify();
                return;
            }
        };
        let agent = if moved.agent == "claude" {
            "Claude Code"
        } else {
            "Codex"
        };
        let lines = vec![
            Line::Text(trf(
                "Add this host’s server entry, and remove {}’s copy from its settings. The file is backed up first. Agents started outside orcxide no longer have it.",
                &[agent],
            )),
            Line::Warning(moved.file.display().to_string()),
            Line::Item(format!("{name} · {}", reached(&moved.server))),
        ];
        let title = trf("Move {} to orcxide?", &[name]);
        let go = Choice::new("confirm-move-server", "Move", true, move |this, _, cx| {
            this.move_server(&moved, cx);
        });
        let ticket = self.next_id();
        let asked = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Add it first, then take it out of the agent's file, so that a failure never loses it.
    fn move_server(&mut self, moved: &Movable, cx: &mut Context<Self>) {
        let server = &moved.server;
        let had = self
            .agents
            .mcp_servers
            .iter()
            .find(|one| one.name == server.name);
        // One that is here already, with the same definition, serves as it is.
        let same = had.is_some_and(|had| {
            (&had.command, &had.args, &had.url) == (&server.command, &server.args, &server.url)
                && self.mcp_values(&server.name) == moved.values
        });
        if !same {
            if !self.add_server(server, cx) {
                return;
            }
            self.keep_moved(server, moved.values.clone(), cx);
            if self.mcp_values(&server.name) != moved.values {
                return;
            }
        }
        if let Err(error) = mcp_move::remove_entry(moved) {
            self.settings.mcp.say(error);
        }
        self.read_mcp();
        cx.notify();
    }

    /// One that an agent has configured: it can be moved or copied, and its file is left as it is.
    fn found_server_row(&self, at: usize, found: &Found, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let server = found.server.clone();
        let have = self
            .agents
            .mcp_servers
            .iter()
            .any(|s| s.name == server.name);
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2()
            .child(div().flex_1().min_w_0().child(server.name.clone()).child(
                div().truncate().text_color(muted).child(format!(
                    "{} · {}",
                    found.source,
                    reached(&server)
                )),
            ))
            .children(mcp_move::movable_from(found.source).then(|| {
                let (source, name) = (found.source, found.server.name.clone());
                word("mcp-move", at, "Move to orcxide").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_to_move_server(source, &name, window, cx);
                    },
                ))
            }))
            .children((!have).then(|| {
                word("mcp-copy", at, "Copy to orcxide").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let mut copied = server.clone();
                        // What can hold a key stays where it is.
                        copied.url = copied.url.as_deref().map(mcp::without_secrets);
                        this.add_server(&copied, cx);
                    },
                ))
            }))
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
