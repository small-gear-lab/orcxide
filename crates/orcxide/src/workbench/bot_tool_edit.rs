// Editing a tool of a bot follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/bots/BotToolEditor.tsx
//   src/renderer/src/components/bots/BotToolDetailsFields.tsx
//   src/renderer/src/components/bots/BotToolSecretRows.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The form that changes one tool of a bot: its name, its address or start command, and its variables. A kept value is
//! never shown again; losing one asks first.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::bot_tools::{self, Values};
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;

/// The tool that is being changed.
pub(super) struct Editing {
    pub(super) old: String,
    server: McpServer,
    /// The command line or address as the field was filled.
    shown: String,
    name: Entity<InputState>,
    source: Entity<InputState>,
    variables: Vec<Variable>,
    new_variable: Entity<InputState>,
    problem: Option<String>,
}

/// What the form describes.
struct Edited {
    server: McpServer,
    values: Values,
    /// The variables whose kept values would be lost.
    lost: Vec<String>,
}

struct Variable {
    name: String,
    value: Entity<InputState>,
}

/// The words of a command as one line that is split into the same words again.
fn joined<'a>(words: impl Iterator<Item = &'a String>) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=@,+%".contains(c);
    let quoted = words.map(|word| {
        if !word.is_empty() && word.chars().all(plain) {
            word.clone()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    });
    quoted.collect::<Vec<_>>().join(" ")
}

/// The scheme, host and port of an address.
fn origin(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let port = if scheme == "https" { ":443" } else { ":80" };
    format!("{scheme}://{}", host.strip_suffix(port).unwrap_or(host)).to_ascii_lowercase()
}

/// What the fields say, as a server.
fn described(
    server: &McpServer,
    name: &str,
    source: &str,
    shown: &str,
) -> Result<McpServer, String> {
    let mut changed = server.clone();
    name.clone_into(&mut changed.name);
    let invalid = || tr("Enter a valid server name and URL or executable.").to_owned();
    if source != shown {
        if server.url.is_some() {
            let url = bot_tools::from_source(source)?.url.ok_or_else(invalid)?;
            changed.url = Some(url);
        } else {
            let mut words = bot_tools::words(source).ok_or_else(invalid)?.into_iter();
            changed.command = Some(words.next().ok_or_else(invalid)?);
            changed.args = words.collect();
        }
    }
    changed.check().map_err(|_| invalid())?;
    Ok(changed)
}

impl Workbench {
    fn masked_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        cx.new(|cx| InputState::new(window, cx).masked(true))
    }

    fn filled_field(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let text = text.to_owned();
        cx.new(|cx| InputState::new(window, cx).default_value(text))
    }

    pub(super) fn edit_tool(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let tools = bot_tools::read(&bot.home).unwrap_or_default();
        let Some(server) = tools.into_iter().find(|tool| tool.name == name) else {
            return;
        };
        let kept = bot_tools::values(&bot.home, name).unwrap_or_default();
        let shown = server
            .url
            .clone()
            .unwrap_or_else(|| joined(server.command.iter().chain(&server.args)));
        // Of a tool at a URL the rows are its headers, whose names are only known from what is kept.
        let rows: Vec<String> = if server.url.is_some() {
            kept.keys().cloned().collect()
        } else {
            server.env_vars.clone()
        };
        let variables = rows
            .iter()
            .map(|variable| {
                let value = Self::masked_field(window, cx);
                let hint = if kept.contains_key(variable) {
                    tr("Saved · type to replace it")
                } else {
                    tr("From your environment")
                };
                value.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
                Variable {
                    name: variable.clone(),
                    value,
                }
            })
            .collect();
        let hint = if server.url.is_some() {
            tr("Header name")
        } else {
            tr("Variable name")
        };
        let new_variable = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let editing = Editing {
            old: server.name.clone(),
            name: Self::filled_field(&server.name, window, cx),
            source: Self::filled_field(&shown, window, cx),
            server,
            shown,
            variables,
            new_variable,
            problem: None,
        };
        if let Some(page) = self.page_mut() {
            page.extras.editing = Some(editing);
        }
        cx.notify();
    }

    fn editing(&mut self) -> Option<&mut Editing> {
        self.page_mut()
            .and_then(|page| page.extras.editing.as_mut())
    }

    fn stop_editing_tool(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.page_mut() {
            page.extras.editing = None;
            cx.notify();
        }
    }

    pub(super) fn add_variable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing() else {
            return;
        };
        let field = editing.new_variable.clone();
        let name = field.read(cx).value().trim().to_owned();
        let header = editing.server.url.is_some();
        let plain = if header {
            bot_tools::header_name(&name)
        } else {
            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        let value = Self::masked_field(window, cx);
        let Some(editing) = self.editing() else {
            return;
        };
        let taken = editing.variables.iter().any(|one| {
            if header {
                one.name.eq_ignore_ascii_case(&name)
            } else {
                one.name == name
            }
        });
        if !plain || taken {
            let problem = if header {
                tr("Each header or environment name must be unique.")
            } else {
                tr("A variable is named by letters, digits and _, once.")
            };
            editing.problem = Some(problem.to_owned());
        } else {
            editing.variables.push(Variable { name, value });
            editing.problem = None;
            field.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    fn drop_variable(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing()
            && at < editing.variables.len()
        {
            editing.variables.remove(at);
            cx.notify();
        }
    }

    fn edited(&mut self, cx: &App) -> Option<Result<Edited, String>> {
        let home = self.bot_here()?.home.clone();
        let editing = self.editing()?;
        let kept = match bot_tools::values(&home, &editing.old) {
            Ok(kept) => kept,
            Err(error) => return Some(Err(error)),
        };
        let name = editing.name.read(cx).value().trim().to_owned();
        let source = editing.source.read(cx).value().trim().to_owned();
        let mut server = match described(&editing.server, &name, &source, &editing.shown) {
            Ok(server) => server,
            Err(error) => return Some(Err(error)),
        };
        let mut values = Values::new();
        if server.command.is_some() {
            server.env_vars = editing.variables.iter().map(|v| v.name.clone()).collect();
        }
        // What was saved for one address is not sent to another site.
        let moved = server.url.as_deref().map(origin) != editing.server.url.as_deref().map(origin);
        for variable in &editing.variables {
            let typed = variable.value.read(cx).value().to_string();
            let saved = kept.get(&variable.name).filter(|_| !moved).cloned();
            let value = Some(typed).filter(|typed| !typed.is_empty());
            match value.or(saved) {
                Some(value) => {
                    values.insert(variable.name.clone(), value);
                }
                // A variable without a value is taken from the environment; a header has no other source.
                None if server.url.is_some() => {
                    return Some(Err(tr(
                        "Enter a valid name and value for every row, or remove the row.",
                    )
                    .to_owned()));
                }
                None => {}
            }
        }
        let lost = kept
            .iter()
            .filter(|(name, value)| values.get(*name) != Some(value))
            .map(|(name, _)| name.clone())
            .collect();
        Some(Ok(Edited {
            server,
            values,
            lost,
        }))
    }

    pub(super) fn save_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Edited {
            server,
            values,
            lost,
        } = match self.edited(cx) {
            Some(Ok(edited)) => edited,
            Some(Err(problem)) => {
                if let Some(editing) = self.editing() {
                    editing.problem = Some(problem);
                    cx.notify();
                }
                return;
            }
            None => return,
        };
        let Some(old) = self.editing().map(|editing| editing.old.clone()) else {
            return;
        };
        // A sign-in is for one address.
        let signed = bot_tools::sign_ins(&bot.home).contains_key(&old);
        let moved = self
            .editing()
            .is_some_and(|editing| editing.server.url != server.url);
        if lost.is_empty() && !(signed && moved) {
            return self.write_tool(&bot, &old, server, values, cx);
        }
        let title = trf("Save the changes to {}?", &[&old]);
        let message = if server.url.is_some() {
            "The saved values of these headers are lost: {}"
        } else {
            "The saved values of these variables are lost: {}"
        };
        let mut lines = Vec::new();
        if !lost.is_empty() {
            lines.push(Line::Warning(trf(message, &[&lost.join(", ")])));
        }
        if signed && moved {
            lines.push(Line::Warning(tr("Its sign-in is ended.").to_owned()));
        }
        let save = Choice::new("replace-values", "Save", true, move |this, _, cx| {
            this.write_tool(&bot, &old, server.clone(), values.clone(), cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![save], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn write_tool(
        &mut self,
        bot: &Bot,
        old: &str,
        server: McpServer,
        values: Values,
        cx: &mut Context<Self>,
    ) {
        let taken = if server.url.is_some() {
            self.codex_taken()
        } else {
            Vec::new()
        };
        let signed = bot_tools::sign_ins(&bot.home).contains_key(old);
        let new = server.name.clone();
        match bot_tools::change(&bot.home, old, server, values, &taken) {
            Ok(()) => {
                if signed && !bot_tools::sign_ins(&bot.home).contains_key(&new) {
                    self.forget_sign_ins(bot, vec![old.to_owned()], cx);
                } else if signed && new != old {
                    let store = self.sign_in_store(bot);
                    let (old, new) = (old.to_owned(), new);
                    cx.background_spawn(async move {
                        if let Err(error) = store.rename(&old, &new) {
                            eprintln!("orcxide: the sign-in of {new}: {error}");
                        }
                    })
                    .detach();
                }
                self.stop_editing_tool(cx);
                self.after_extras(bot, Ok(()), cx);
            }
            Err(problem) => {
                if let Some(editing) = self.editing() {
                    editing.problem = Some(problem);
                }
                cx.notify();
            }
        }
    }

    /// The variables of a tool that a program starts, or the headers of one at a URL.
    fn tool_rows(editing: &Editing, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let starts = editing.server.command.is_some();
        let variables = editing.variables.iter().enumerate().map(|(at, variable)| {
            let remove = Button::new(("drop-variable", at))
                .icon(IconName::Close)
                .xsmall()
                .debug_selector(move || format!("drop-variable-{at}"))
                .on_click(cx.listener(move |this, _, _, cx| this.drop_variable(at, cx)));
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(relative(0.35))
                        .truncate()
                        .child(variable.name.clone()),
                )
                .child(div().flex_1().child(Input::new(&variable.value).small()))
                .child(remove)
        });
        let add = div()
            .flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&editing.new_variable).small()),
            )
            .child(
                button(
                    "add-variable",
                    if editing.server.command.is_some() {
                        tr("Add variable")
                    } else {
                        tr("Add header")
                    },
                    false,
                    cx,
                )
                .debug_selector(|| "add-variable".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.add_variable(window, cx))),
            );
        div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child(tr(if starts {
                        "Variables"
                    } else {
                        "Headers"
                    })))
                    .children(variables)
                    .child(add)
                    .children((!starts).then(|| {
                        div().text_xs().text_color(muted).child(tr(
                            "Saved values stay private. Leave a saved value blank to keep it, enter a value to replace it, or remove its row to delete it.",
                        ))
                    }))
    }

    pub(super) fn tool_editor(editing: &Editing, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .child(div().text_xs().text_color(muted).child(tr(title)))
                .child(Input::new(input).small())
        };
        div()
            .debug_selector(|| "tool-editor".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(titled("Name", &editing.name))
            .child(titled("Server URL or start command", &editing.source))
            .child(Self::tool_rows(editing, cx))
            .children(
                editing
                    .problem
                    .clone()
                    .map(|said| div().text_xs().text_color(cx.theme().danger).child(said)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("cancel-tool", tr("Cancel"), false, cx)
                            .on_click(cx.listener(|this, _, _, cx| this.stop_editing_tool(cx))),
                    )
                    .child(
                        button("save-tool", tr("Save changes"), true, cx)
                            .debug_selector(|| "save-tool".to_owned())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_tool(window, cx)),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
impl Workbench {
    /// Type into the form of a tool: the source, and the value of the variable at `at`.
    pub(super) fn type_tool(
        &mut self,
        source: Option<&'static str>,
        value: Option<(usize, &'static str)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = self.editing().expect("a form");
        let source = source.map(|text| (editing.source.clone(), text));
        let value = value.map(|(at, text)| (editing.variables[at].value.clone(), text));
        for (input, text) in source.into_iter().chain(value) {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::joined;
    use crate::bot_tools::words;

    #[test]
    fn a_command_line_is_split_into_the_same_words_again() {
        let given: Vec<String> = ["run", "a b", "it's", "", "--x=1", "$HOME", "\\n"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(words(&joined(given.iter())), Some(given));
    }
}
