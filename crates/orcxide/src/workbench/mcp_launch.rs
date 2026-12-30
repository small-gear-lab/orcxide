// Editing how a server is started or reached follows Orca (https://github.com/stablyai/orca), commit a89d54042:
//   src/renderer/src/components/settings/mcp-servers/McpServerLaunchGroup.tsx
//   src/renderer/src/components/settings/mcp-servers/McpServerDraftFields.tsx
//   src/renderer/src/components/settings/mcp-servers/mcp-server-launch-args.ts
//   src/shared/bots/tools/bot-tool-draft.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The "Launch" or "Connection" of a server in its details: its name, and its command and arguments or its address.
//! What is saved goes with a rename; it never goes to another destination.

use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use crate::bot_tools;
use crate::i18n::{tr, trf};
use crate::mcp::{self, McpServer};
use crate::status::quote;

/// The fields of the server whose details are shown, as they stand.
pub(super) struct Launch {
    of: String,
    name: Entity<InputState>,
    /// The command of a server that is started, or the address of one that is reached.
    target: Entity<InputState>,
    args: Entity<InputState>,
    /// The arguments cannot be written on one line that reads back the same.
    fixed: bool,
}

/// `args` on one line, quoted only where an argument needs it; `None` when the line would not read back the same.
fn line_of(args: &[String]) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    let word = |arg: &String| {
        if !arg.is_empty() && arg.chars().all(plain) {
            arg.clone()
        } else {
            quote(arg)
        }
    };
    let line = args.iter().map(word).collect::<Vec<_>>().join(" ");
    let back = !line.contains(['\r', '\n']) && mcp::words(&line).is_ok_and(|back| back == args);
    back.then_some(line)
}

/// The scheme, host and port of an address.
fn origin(url: &str) -> &str {
    let after = url.find("://").map_or(0, |at| at + 3);
    let end = url[after..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |at| after + at);
    &url[..end]
}

/// Whether what is saved for `old` would be handed somewhere else by `new`.
fn goes_elsewhere(old: &McpServer, new: &McpServer) -> bool {
    old.command != new.command || old.url.as_deref().map(origin) != new.url.as_deref().map(origin)
}

impl Workbench {
    pub(super) fn mcp_launch(name: &str, window: &mut Window, cx: &mut Context<Self>) -> Launch {
        let input =
            |window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx));
        Launch {
            of: name.to_owned(),
            name: input(window, cx),
            target: input(window, cx),
            args: input(window, cx),
            fixed: false,
        }
    }

    /// Put what `server` says in the fields.
    pub(super) fn fill_launch(
        &mut self,
        server: &McpServer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(launch) = &mut self.settings.mcp.launch else {
            return;
        };
        let line = line_of(&server.args);
        launch.fixed = line.is_none();
        let target = server.command.clone().or_else(|| server.url.clone());
        let set = |field: &Entity<InputState>, text: String, window: &mut Window, cx: &mut App| {
            field.update(cx, |field, cx| field.set_value(text, window, cx));
        };
        set(&launch.name, server.name.clone(), window, cx);
        set(&launch.target, target.unwrap_or_default(), window, cx);
        let args = line.unwrap_or_else(|| server.args.join(" "));
        set(&launch.args, args, window, cx);
        cx.notify();
    }

    /// The server as the fields say it, or what is wrong with them.
    fn drafted_server(&self, server: &McpServer, cx: &App) -> Result<McpServer, String> {
        let Some(launch) = &self.settings.mcp.launch else {
            return Ok(server.clone());
        };
        let text = |field: &Entity<InputState>| field.read(cx).value().to_string();
        let mut drafted = server.clone();
        text(&launch.name).trim().clone_into(&mut drafted.name);
        let target = text(&launch.target).trim().to_owned();
        if server.command.is_some() {
            drafted.command = Some(target);
            let line = text(&launch.args);
            if !launch.fixed {
                drafted.args = mcp::words(&line)?;
            }
        } else {
            drafted.url = Some(target);
        }
        Ok(drafted)
    }

    fn launch_dirty(&self, server: &McpServer, cx: &App) -> bool {
        !self
            .drafted_server(server, cx)
            .is_ok_and(|new| new == *server)
    }

    /// Why the fields cannot be saved.
    fn launch_wrong(&self, old: &McpServer, new: &McpServer) -> Option<String> {
        if let Err(wrong) = new.check() {
            return Some(wrong);
        }
        let taken = new.name != old.name
            && self
                .agents
                .mcp_servers
                .iter()
                .any(|one| one.name == new.name);
        if taken {
            return Some(trf(
                "A server named {} already exists. Choose another name.",
                &[&new.name],
            ));
        }
        let address = new
            .url
            .as_deref()
            .map(|url| bot_tools::from_source(url).map(|read| read.url));
        match address {
            Some(Err(wrong)) => return Some(wrong),
            Some(Ok(None)) => {
                return Some(
                    tr("Use an HTTP or HTTPS URL without embedded credentials.").to_owned(),
                );
            }
            _ => {}
        }
        if new.command.as_deref() == Some("") {
            return Some(tr("Enter a valid server name and URL or executable.").to_owned());
        }
        let moved = goes_elsewhere(old, new) && !self.mcp_values(&old.name).is_empty();
        moved.then(|| {
            tr("The credential destination changed. Re-enter saved values or remove their rows.")
                .to_owned()
        })
    }

    /// Save the fields; a sign-in that a new address ends is asked about first.
    pub(super) fn save_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(of) = self.settings.mcp.launch.as_ref().map(|l| l.of.clone()) else {
            return;
        };
        let Some(old) = self.agents.mcp_servers.iter().find(|s| s.name == of) else {
            return;
        };
        let old = old.clone();
        let new = match self.drafted_server(&old, cx) {
            Ok(new) if new == old => return,
            Ok(new) => new,
            Err(error) => {
                self.settings.mcp.say(error);
                cx.notify();
                return;
            }
        };
        if let Some(wrong) = self.launch_wrong(&old, &new) {
            self.settings.mcp.say(wrong);
            cx.notify();
            return;
        }
        if old.url != new.url && self.mcp_signed_in(&old.name) {
            let title = trf("Save the changes to {}?", &[&old.name]);
            let lines = vec![
                Line::Warning(trf(
                    "Its sign-in is deleted; sign in again for the new address. {}",
                    &[&mcp::without_secrets(
                        old.url.as_deref().unwrap_or_default(),
                    )],
                )),
                Line::Item(mcp::without_secrets(new.url.as_deref().unwrap_or_default())),
            ];
            let save = Choice::new("confirm-launch", "Save", true, move |this, window, cx| {
                this.keep_launch(&old, &new, window, cx);
            });
            let ticket = self.next_id();
            let asked = Confirmation::new(title, lines, vec![save], ticket, cx);
            self.ask_confirmation(asked, window, cx);
            return;
        }
        self.keep_launch(&old, &new, window, cx);
    }

    fn keep_launch(
        &mut self,
        old: &McpServer,
        new: &McpServer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What is kept goes first: it refuses without changing anything.
        if let Err(error) = self.carry_mcp(old, new, cx) {
            self.settings.mcp.say(error);
            cx.notify();
            return;
        }
        if !self.put_server(&old.name, Some(new), cx) {
            return;
        }
        self.settings.mcp.changed(&new.name);
        self.settings.mcp.renamed(&old.name, &new.name);
        let server = new.clone();
        self.settings.mcp.fields = Some(Self::mcp_fields(&server.name, window, cx));
        self.settings.mcp.launch = Some(Self::mcp_launch(&server.name, window, cx));
        self.fill_launch(&server, window, cx);
    }

    /// The group of the details that edits how `server` is started or reached.
    pub(super) fn mcp_launch_group(&self, server: &McpServer, cx: &Context<Self>) -> Option<Div> {
        let launch = self.settings.mcp.launch.as_ref()?;
        if launch.of != server.name {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let command = server.command.is_some();
        let row = |label: &'static str, field: &Entity<InputState>, fixed: bool| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w_24().child(tr(label)))
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(field).small().disabled(fixed)),
                )
        };
        let dirty = self.launch_dirty(server, cx);
        let saved = server.clone();
        let buttons = dirty.then(|| {
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    button("mcp-launch-cancel", tr("Cancel"), false, cx)
                        .debug_selector(|| "mcp-launch-cancel".to_owned())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settings.mcp.said = None;
                            this.fill_launch(&saved, window, cx);
                        })),
                )
                .child(
                    button("mcp-launch-save", tr("Save changes"), true, cx)
                        .debug_selector(|| "mcp-launch-save".to_owned())
                        .on_click(cx.listener(|this, _, window, cx| this.save_launch(window, cx))),
                )
        });
        let title = if command { "Launch" } else { "Connection" };
        let enter = cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "enter" {
                cx.stop_propagation();
                this.save_launch(window, cx);
            }
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .capture_key_down(enter)
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
                .child(row("Name", &launch.name, false))
                .child(row(
                    if command { "Command" } else { "URL" },
                    &launch.target,
                    false,
                ))
                .children(command.then(|| row("Arguments", &launch.args, launch.fixed)))
                .children(launch.fixed.then(|| {
                    div().text_color(muted).child(tr(
                        "These arguments contain special characters or line breaks and can’t be edited inline.",
                    ))
                }))
                .children(buttons),
        )
    }

    pub(super) fn mcp_signed_in(&self, name: &str) -> bool {
        self.mcp_home()
            .is_some_and(|home: PathBuf| bot_tools::sign_ins(&home).contains_key(name))
    }

    #[cfg(test)]
    pub(super) fn type_launch(
        &self,
        name: &str,
        target: &str,
        args: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let launch = self.settings.mcp.launch.as_ref().expect("open");
        for (field, text) in [
            (launch.name.clone(), name),
            (launch.target.clone(), target),
            (launch.args.clone(), args),
        ] {
            field.update(cx, |field, cx| field.set_value(text.to_owned(), window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{McpServer, goes_elsewhere, line_of, origin};

    #[test]
    fn arguments_are_offered_as_a_line_that_reads_back() {
        let args: Vec<String> = ["-y", "a server", "it's", ""].map(str::to_owned).into();
        let line = line_of(&args).expect("a line");
        assert_eq!(crate::mcp::words(&line).expect("read"), args);
        assert_eq!(line_of(&["a\nb".to_owned()]), None);
    }

    #[test]
    fn another_host_or_command_is_another_destination() {
        assert_eq!(origin("https://host:1/mcp?k=v"), "https://host:1");
        let at = |url: &str| McpServer {
            url: Some(url.to_owned()),
            ..McpServer::default()
        };
        assert!(!goes_elsewhere(&at("https://a/x"), &at("https://a/y")));
        assert!(goes_elsewhere(&at("https://a/x"), &at("https://b/x")));
        assert!(goes_elsewhere(&at("https://a/x"), &at("http://a/x")));
    }
}
