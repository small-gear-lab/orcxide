// The dialog that adds a server follows Orca (https://github.com/stablyai/orca), commit a89d54042:
//   src/renderer/src/components/settings/mcp-servers/McpServersAddDialog.tsx
//   src/renderer/src/components/settings/mcp-servers/McpCustomServerStep.tsx
//   src/renderer/src/components/bots/tools/BotToolEditor.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Add a server": the catalog, and what is pasted or typed for any other server.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::mcp_catalog::{Category, GITHUB, listed};
use super::mcp_servers::chip;
use crate::bot_apps::{App as Listed, Variable, host_of};
use crate::bot_tools::Values;
use crate::i18n::{tr, trf};
use crate::mcp::{self, McpServer};
use crate::{bot_tool_paste, bot_tools};

/// The dialog that adds a server.
pub(super) struct Form {
    /// The repository or folder whose settings it was opened from: what is added is on there alone.
    only: Option<PathBuf>,
    pub(super) name: Entity<InputState>,
    pub(super) pasted: Entity<TextareaState>,
    /// The group of the catalog that is listed; all of them without one.
    category: Option<Category>,
    /// Headers or variables that are typed for the one server that is added: their name and value.
    rows: Vec<(Entity<InputState>, Entity<InputState>)>,
    /// Of several servers that a paste names, those that were unchecked.
    left: BTreeSet<String>,
    search: Entity<InputState>,
    /// The app of the catalog whose site or host is being chosen, the site, and the field for the host.
    choosing: Option<(&'static str, Option<&'static str>)>,
    host: Entity<InputState>,
}

/// The server as it is added for `place` alone, when the dialog was opened for one.
fn placed(mut server: McpServer, place: Option<&PathBuf>) -> McpServer {
    if let Some(place) = place {
        server.only_directories = true;
        server.directories = vec![place.clone()];
    }
    server
}

impl Workbench {
    pub(super) fn open_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx));
        let pasted = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        self.settings.mcp.said = None;
        let category = None;
        // The fields under it follow what it says.
        cx.observe(&pasted, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search servers")));
        let host = cx.new(|cx| InputState::new(window, cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        self.settings.mcp.form = Some(Form {
            only: None,
            search,
            choosing: None,
            host,
            name,
            pasted,
            category,
            rows: Vec::new(),
            left: BTreeSet::new(),
        });
        self.focus_mcp_form(window, cx);
        cx.notify();
    }

    /// "Add a server for this repo".
    pub(super) fn open_mcp_form_for(
        &mut self,
        place: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_mcp_form(window, cx);
        if let Some(form) = &mut self.settings.mcp.form {
            form.only = Some(place);
        }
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

    #[cfg(test)]
    pub(super) fn search_mcp_catalog(&self, text: &str, window: &mut Window, cx: &mut App) {
        if let Some(form) = &self.settings.mcp.form {
            let search = form.search.clone();
            search.update(cx, |search, cx| {
                search.set_value(text.to_owned(), window, cx);
            });
        }
    }

    fn close_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.mcp.form = None;
        self.settings.mcp.said = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The servers that the paste names, each under the name it would be added with and with its values; one
    /// whose own name is taken is told apart.
    fn pasted_servers(&self, cx: &App) -> Result<Vec<(McpServer, Values, bool)>, String> {
        let Some(form) = &self.settings.mcp.form else {
            return Ok(Vec::new());
        };
        let mut pasted = bot_tool_paste::servers(&form.pasted.read(cx).value())?;
        let typed = form.name.read(cx).value().trim().to_owned();
        if let [(server, named, values)] = &mut pasted[..] {
            if !typed.is_empty() {
                server.name = typed;
                *named = true;
            }
            for (name, value) in &form.rows {
                let name = name.read(cx).value().trim().to_owned();
                let value = value.read(cx).value().to_string();
                if name.is_empty() && value.is_empty() {
                    continue;
                }
                if name.is_empty() || value.is_empty() {
                    return Err(tr(
                        "Enter a valid name and value for every row, or remove the row.",
                    )
                    .to_owned());
                }
                if server.command.is_some() && !server.env_vars.contains(&name) {
                    server.env_vars.push(name.clone());
                }
                values.retain(|old, _| !old.eq_ignore_ascii_case(&name) || server.url.is_none());
                values.insert(name, value);
            }
            // GitHub's token is typed alone; its header wants it behind "Bearer".
            if server.url.as_deref() == Some(GITHUB.url)
                && let Some(token) = values.get_mut("Authorization")
                && !token.trim().contains(char::is_whitespace)
            {
                *token = format!("Bearer {}", token.trim());
            }
        }
        let mut names: Vec<String> = self
            .agents
            .mcp_servers
            .iter()
            .map(|server| server.name.clone())
            .collect();
        Ok(pasted
            .into_iter()
            .map(|(mut server, named, values)| {
                // A name that was made up gets a number; one that was chosen stays, and is refused.
                if !named {
                    let base = server.name.clone();
                    let mut number = 2;
                    while names.contains(&server.name) {
                        server.name = format!("{base}-{number}");
                        number += 1;
                    }
                }
                let taken = names.contains(&server.name);
                names.push(server.name.clone());
                (server, values, taken)
            })
            .collect())
    }

    /// Add what the fields say, all of it or nothing.
    pub(super) fn save_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.settings.mcp.form else {
            return;
        };
        let left = form.left.clone();
        let only_in = form.only.clone();
        let picked = self.pasted_servers(cx).and_then(|mut servers| {
            if let [(server, _, true)] = &servers[..] {
                return Err(trf(
                    "A server named {} already exists. Choose another name.",
                    &[&server.name],
                ));
            }
            servers.retain(|(server, _, taken)| !taken && !left.contains(&server.name));
            if servers.is_empty() {
                return Err(tr("Check a server to add.").to_owned());
            }
            for (server, values, _) in &servers {
                server.check()?;
                let wrong = server.url.is_some()
                    && !values.iter().all(|(name, value)| {
                        bot_tools::header_name(name) && !value.contains(['\r', '\n', '\0'])
                    });
                if wrong {
                    return Err(tr(
                        "Enter a valid name and value for every row, or remove the row.",
                    )
                    .to_owned());
                }
            }
            Ok(servers)
        });
        match picked {
            Ok(servers) => {
                let only = match &servers[..] {
                    [(server, _, _)] => Some(server.clone()),
                    _ => None,
                };
                for (server, values, _) in servers {
                    let server = placed(server, only_in.as_ref());
                    if !self.add_server(&server, cx) {
                        return;
                    }
                    self.keep_moved(&server, values, cx);
                }
                // What could not be kept is told where it is seen.
                if self.settings.mcp.said.is_none() {
                    self.close_mcp_form(window, cx);
                    if let Some(server) = only {
                        self.follow_added(placed(server, only_in.as_ref()), window, cx);
                    }
                }
            }
            Err(error) => {
                self.settings.mcp.say(error);
                cx.notify();
            }
        }
    }

    fn add_value_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Name")));
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(tr("Value"))
        });
        if let Some(form) = &mut self.settings.mcp.form {
            form.rows.push((name, value));
            cx.notify();
        }
    }

    /// The headers or variables of the one server that the paste names.
    fn paste_value_rows(
        form: &Form,
        server: &McpServer,
        values: &Values,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let over_http = server.url.is_some();
        let pasted = values.keys().map(|name| {
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().truncate().child(name.clone()))
                .child(div().text_color(muted).child(tr("Saved")))
        });
        let rows = form.rows.iter().enumerate().map(|(at, (name, value))| {
            let remove = div()
                .id(("mcp-row-remove", at))
                .px_1()
                .cursor_pointer()
                .child(tr("Remove"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.settings.mcp.form {
                        form.rows.remove(at);
                        cx.notify();
                    }
                }));
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().child(Input::new(name).small()))
                .child(div().flex_1().child(Input::new(value).small()))
                .child(remove)
        });
        let more = if over_http {
            "Add header"
        } else {
            "Add variable"
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr(if over_http { "Headers" } else { "Variables" })),
            )
            .children(pasted)
            .children(rows)
            .child(
                div().flex().child(
                    button("mcp-row-add", tr(more), false, cx)
                        .debug_selector(|| "mcp-row-add".to_owned())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.add_value_row(window, cx)),
                        ),
                ),
            )
    }

    /// Several servers that a paste names, to be added together.
    fn many_rows(form: &Form, servers: &[(McpServer, Values, bool)], cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = servers.iter().enumerate().map(|(at, (server, _, taken))| {
            let name = server.name.clone();
            let on = !taken && !form.left.contains(&name);
            let said = if *taken {
                tr("Added").to_owned()
            } else {
                server
                    .url
                    .as_deref()
                    .map_or_else(|| bot_tools::detail(server), mcp::without_secrets)
            };
            let chosen = chip("mcp-pasted", at, server.name.clone(), on, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(form) = &mut this.settings.mcp.form {
                        if !form.left.remove(&name) {
                            form.left.insert(name.clone());
                        }
                        cx.notify();
                    }
                },
            ));
            div().flex().items_center().gap_2().child(chosen).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(said),
            )
        });
        div().flex().flex_col().gap_1().children(rows)
    }

    /// Add one of the catalog. GitHub is put in the fields for its token, and one with several sites or hosts is
    /// asked which first.
    fn add_listed(&mut self, app: &'static Listed, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.settings.mcp.form else {
            return;
        };
        if app.id == GITHUB.id {
            let (name, pasted) = (form.name.clone(), form.pasted.clone());
            name.update(cx, |name, cx| name.set_value(app.id, window, cx));
            pasted.update(cx, |pasted, cx| {
                pasted.set_value(app.url, window, cx);
                pasted.focus(window, cx);
            });
            form.rows.clear();
            self.add_value_row(window, cx);
            if let Some((header, _)) = self.settings.mcp.form.as_ref().and_then(|f| f.rows.first())
            {
                header.clone().update(cx, |header, cx| {
                    header.set_value("Authorization", window, cx);
                });
            }
            return;
        }
        let value = match app.variable {
            Variable::None => Some(String::new()),
            _ if form.choosing.map(|(id, _)| id) != Some(app.id) => {
                form.choosing = Some((app.id, None));
                cx.notify();
                return;
            }
            Variable::Sites { .. } => Some(
                form.choosing
                    .and_then(|(_, site)| site)
                    .unwrap_or_default()
                    .to_owned(),
            ),
            Variable::Host { .. } => host_of(&form.host.read(cx).value()),
        };
        let Some(value) = value else {
            let said = trf("Enter a host name, like {}.", &["gitlab.example.com"]);
            self.settings.mcp.say(said);
            cx.notify();
            return;
        };
        let server = McpServer {
            name: app.id.to_owned(),
            url: Some(app.url_at(&value)),
            ..McpServer::default()
        };
        let only_in = self
            .settings
            .mcp
            .form
            .as_ref()
            .and_then(|f| f.only.as_ref());
        let server = placed(server, only_in);
        if self.add_server(&server, cx) {
            self.close_mcp_form(window, cx);
            self.follow_added(server, window, cx);
        }
    }

    /// The choice of the site or host of `app`, and the button that adds it then.
    fn listed_blank(form: &Form, app: &'static Listed, cx: &Context<Self>) -> Option<Div> {
        let (id, picked) = form.choosing?;
        if id != app.id {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let blank = match &app.variable {
            Variable::None => return None,
            Variable::Sites { label, sites } => {
                let choices = sites.iter().enumerate().map(|(at, &(name, place, value))| {
                    let said = format!("{name} · {}", tr(place));
                    let on = picked.map_or(at == 0, |picked| picked == value);
                    chip("mcp-site", at, said, on, cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(form) = &mut this.settings.mcp.form {
                                form.choosing = Some((app.id, Some(value)));
                                cx.notify();
                            }
                        },
                    ))
                });
                div()
                    .child(tr(label))
                    .child(div().flex().flex_wrap().gap_1().children(choices))
            }
            Variable::Host { label, hint, .. } => div()
                .child(tr(label))
                .child(Input::new(&form.host).small())
                .child(div().text_color(muted).child(tr(hint))),
        };
        let go = button("mcp-listed-go", tr("Add"), true, cx)
            .debug_selector(|| "mcp-listed-go".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| this.add_listed(app, window, cx)));
        Some(blank.child(div().flex().justify_end().child(go)))
    }

    /// The server of the settings that is `app`: of its name, or at one of its addresses.
    fn listed_as(&self, app: &Listed) -> Option<&McpServer> {
        let bare = |url: &str| url.trim_end_matches('/').to_owned();
        let usual = bare(&app.url_at(""));
        self.agents.mcp_servers.iter().find(|server| {
            server.name == app.id
                || server
                    .url
                    .as_deref()
                    .is_some_and(|url| bare(url) == usual || app.elsewhere(url).is_some())
        })
    }

    /// The catalog: a search, chips that narrow it, and a row for each server.
    fn mcp_catalog(&self, form: &Form, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let chosen = form.category;
        let all = std::iter::once(None).chain(Category::ALL.into_iter().filter_map(|category| {
            listed()
                .any(|app| Category::of(app) == category)
                .then_some(Some(category))
        }));
        let chips = all.enumerate().map(|(at, category)| {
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
        let query = form.search.read(cx).value().to_string();
        let rows: Vec<Div> = listed()
            .filter(|app| {
                chosen.is_none_or(|category| Category::of(app) == category)
                    && app.matches(&query, tr(app.line))
            })
            .map(|app| {
                let have = self.listed_as(app).map(|server| server.name.clone());
                let act = |said: &'static str, id: String| {
                    let selector = id.clone();
                    div()
                        .id(SharedString::from(id))
                        .debug_selector(move || selector)
                        .px_2()
                        .cursor_pointer()
                        .child(tr(said))
                };
                let action = if let Some(name) = have {
                    div()
                        .flex()
                        .gap_2()
                        .child(div().text_color(muted).child(tr("Added")))
                        .child(act("Manage", format!("mcp-manage-{}", app.id)).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.close_mcp_form(window, cx);
                                this.show_server(&name, window, cx);
                            }),
                        ))
                } else {
                    div().child(act("Add", format!("mcp-add-{}", app.id)).on_click(
                        cx.listener(move |this, _, window, cx| this.add_listed(app, window, cx)),
                    ))
                };
                div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(app.name)
                                    .child(div().truncate().text_color(muted).child(tr(app.line))),
                            )
                            .child(action),
                    )
                    .children(Self::listed_blank(form, app, cx))
            })
            .collect();
        let none = rows
            .is_empty()
            .then(|| trf("No server matches “{}”.", &[&query]));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Input::new(&form.search).small())
            .child(div().flex().flex_wrap().gap_1().children(chips))
            .child(
                div()
                    .id("mcp-catalog")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .children(rows)
                    .children(none),
            )
    }

    /// The title of the dialog, and its content.
    pub(super) fn mcp_form_view(&self, cx: &Context<Self>) -> Option<(&'static str, AnyElement)> {
        let form = self.settings.mcp.form.as_ref()?;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let pasted = self.pasted_servers(cx).unwrap_or_default();
        let several = pasted.len() > 1;
        let adds = pasted
            .iter()
            .filter(|(server, _, taken)| !taken && !form.left.contains(&server.name))
            .count();
        let add = if several {
            trf("Add {} servers", &[&adds.to_string()])
        } else {
            tr("Add").to_owned()
        };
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
            .child(self.mcp_catalog(form, cx))
            .child(heading("Custom server"))
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Paste a server URL, start command or config, or enter the details yourself.",
            )))
            .children((!several).then(|| heading("Name")))
            .children((!several).then(|| Input::new(&form.name)))
            .child(heading("Server URL, start command or config"))
            .child(Textarea::new(&form.pasted))
            .children(match &pasted[..] {
                [(server, values, _)] => Some(Self::paste_value_rows(form, server, values, cx)),
                [] => None,
                _ => Some(Self::many_rows(form, &pasted, cx)),
            })
            .children(self.settings.mcp.said.clone())
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(button("mcp-cancel", tr("Cancel"), false, cx).on_click(
                        cx.listener(|this, _, window, cx| this.close_mcp_form(window, cx)),
                    ))
                    .child(button("mcp-save", add, true, cx).on_click(
                        cx.listener(|this, _, window, cx| this.save_mcp_form(window, cx)),
                    )),
            );
        Some((tr("Add a server"), body.into_any_element()))
    }
}
