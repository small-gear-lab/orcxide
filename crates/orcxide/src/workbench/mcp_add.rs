// The dialog that adds a server follows Orca (https://github.com/stablyai/orca), commit a89d54042:
//   src/renderer/src/components/settings/mcp-servers/McpServersAddDialog.tsx
//   src/renderer/src/components/settings/mcp-servers/McpCustomServerStep.tsx
//   src/renderer/src/components/bots/tools/BotToolEditor.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Add a server": the catalog, and what is pasted or typed for any other server.

use std::collections::BTreeSet;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::mcp_catalog::{APPS, App as Listed, Category};
use super::mcp_servers::chip;
use crate::bot_tools::Values;
use crate::i18n::{tr, trf};
use crate::mcp::{self, McpServer};
use crate::{bot_tool_paste, bot_tools};

/// The dialog that adds a server.
pub(super) struct Form {
    pub(super) name: Entity<InputState>,
    pub(super) pasted: Entity<TextareaState>,
    /// The group of the catalog that is listed; all of them without one.
    category: Option<Category>,
    /// Headers or variables that are typed for the one server that is added: their name and value.
    rows: Vec<(Entity<InputState>, Entity<InputState>)>,
    /// Of several servers that a paste names, those that were unchecked.
    left: BTreeSet<String>,
}

impl Workbench {
    pub(super) fn open_mcp_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx));
        let pasted = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 8));
        self.settings.mcp.said = None;
        let category = None;
        // The fields under it follow what it says.
        cx.observe(&pasted, |_, _, cx| cx.notify()).detach();
        self.settings.mcp.form = Some(Form {
            name,
            pasted,
            category,
            rows: Vec::new(),
            left: BTreeSet::new(),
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
                    if !self.add_server(&server, cx) {
                        return;
                    }
                    self.keep_moved(&server, values, cx);
                }
                // What could not be kept is told where it is seen.
                if self.settings.mcp.said.is_none() {
                    self.close_mcp_form(window, cx);
                    if let Some(server) = only {
                        self.follow_added(server, window, cx);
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
            self.follow_added(server, window, cx);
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
            .child(self.mcp_catalog(form.category, cx))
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
