// The tray of the MCP servers above the composer, its rows and their words follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/renderer/src/components/native-chat/mcp/NativeChatMcpTray.tsx
//   src/renderer/src/components/native-chat/mcp/NativeChatMcpServerRow.tsx
//   src/renderer/src/components/native-chat/mcp/native-chat-mcp-server-text.ts
//   src/shared/agent-session/view/agent-session-mcp-server-presentation.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The MCP servers of a structured chat, with how each is, the sign-in to one and the switch that turns it off.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Chat;
use crate::i18n::{tr, trf};
use crate::structured::Order;
use crate::structured::mcp::{self, Server, State};
use crate::workbench::Workbench;
use crate::workbench::agent_input::Kept;
use crate::workbench::composer::Written;

/// What the window holds of the tray; the servers are told by the client of the chat.
#[derive(Default)]
pub(super) struct Tray {
    pub(super) open: bool,
    pub(super) mcp: mcp::Mcp,
    /// The server whose sign-in was asked for here, so that its page is opened once, and only by who asked.
    signing_in: Option<String>,
}

impl Tray {
    /// Take what the client says now; the page to open, when one is waited for.
    pub(super) fn told(&mut self, mcp: mcp::Mcp) -> Option<String> {
        self.mcp = mcp;
        let server = self.signing_in.as_ref()?;
        if self
            .mcp
            .failure
            .as_ref()
            .is_some_and(|(of, _)| of == server)
        {
            self.signing_in = None;
            return None;
        }
        let begun = self.mcp.sign_in.as_ref()?;
        if begun.server != *server {
            return None;
        }
        self.signing_in = None;
        Some(begun.url.clone())
    }
}

/// The heading of the servers that the agent found in `source`.
fn source_label(source: &str) -> String {
    match source {
        "claudeai" => "claude.ai".to_owned(),
        "project" => tr("Project").to_owned(),
        "local" => tr("Local").to_owned(),
        "user" => tr("User").to_owned(),
        "dynamic" => tr("Session").to_owned(),
        "plugin" => tr("Plugin").to_owned(),
        other => {
            let mut letters = other.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    }
}

/// The name of a server under its heading.
fn shown_name(server: &Server) -> &str {
    let claude_ai = server.source.as_deref() == Some("claudeai");
    server
        .name
        .strip_prefix("claude.ai ")
        .filter(|rest| claude_ai && !rest.is_empty())
        .unwrap_or(&server.name)
}

/// The counts of the header; a sign-in under way stands in their place.
fn summary(mcp: &mcp::Mcp) -> Vec<(String, bool)> {
    if let Some(sign_in) = &mcp.sign_in {
        let server = mcp.servers.iter().find(|s| s.name == sign_in.server);
        let name = server.map_or(sign_in.server.as_str(), shown_name);
        return vec![(trf("signing in to {}", &[name]), false)];
    }
    if !mcp.read {
        return vec![(tr("Loading…").to_owned(), false)];
    }
    if mcp.servers.is_empty() {
        return vec![(tr("None set up for this chat").to_owned(), false)];
    }
    let count = |state| mcp.servers.iter().filter(|s| s.state == state).count();
    [
        (count(State::Connected), "{} connected", false),
        (count(State::NeedsAuth), "{} need sign-in", true),
        (count(State::Failed), "{} failed", false),
    ]
    .into_iter()
    .filter(|&(count, ..)| count > 0)
    .map(|(count, said, warns)| (trf(said, &[&count.to_string()]), warns))
    .collect()
}

impl Workbench {
    /// Order `order` of the client of the structured chat.
    pub(super) fn order_chat(&mut self, order: &Order, cx: &Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        let (pane, kind) = (chat.pane, chat.kind().to_owned());
        let told = serde_json::to_string(order).unwrap_or_default();
        let keys = Written::Keys(crate::acp::input::told(&told));
        self.write_to(pane, &kind, vec![(Duration::ZERO, keys)], Kept::Nothing, cx);
    }

    fn order_server(&mut self, order: mcp::Order, cx: &Context<Self>) {
        if let Some(chat) = &mut self.chat {
            match &order {
                mcp::Order::SignIn { server } => chat.tray.signing_in = Some(server.clone()),
                mcp::Order::Dismiss => chat.tray.signing_in = None,
                _ => {}
            }
        }
        self.order_chat(&Order::Mcp(order), cx);
    }

    /// Open the tray and have the servers read, as `/mcp` of a structured chat does. False for another chat.
    pub(in crate::workbench) fn open_mcp_tray(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let structured = |chat: &&mut Chat| crate::structured::marker(&chat.status_file).exists();
        let Some(chat) = self.chat.as_mut().filter(structured) else {
            return false;
        };
        chat.tray.open = true;
        let input = chat.composer.input.clone();
        input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.order_server(mcp::Order::Status, cx);
        cx.notify();
        true
    }

    fn close_mcp_tray(&mut self, cx: &mut Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.tray.open = false;
        }
        cx.notify();
    }

    /// The buttons of the row of a server: what can be done with it now.
    fn server_actions(tray: &Tray, at: usize, server: &Server, cx: &Context<Self>) -> Vec<Button> {
        let mcp = &tray.mcp;
        let signing = mcp.sign_in.as_ref().filter(|s| s.server == server.name);
        let button = |what: &'static str, label: &'static str| {
            Button::new((what, at))
                .debug_selector(move || format!("mcp-{what}-{at}"))
                .xsmall()
                .label(tr(label))
                .disabled(mcp.pending.is_some())
        };
        let order = |button: Button, order: mcp::Order| {
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.order_server(order.clone(), cx);
            }))
        };
        let name = || server.name.clone();
        match signing {
            Some(sign_in) => {
                let first = if sign_in.callback {
                    let url = sign_in.url.clone();
                    button("open", "Open again")
                        .ghost()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                } else {
                    order(
                        button("done", "Done"),
                        mcp::Order::Reconnect { server: name() },
                    )
                };
                let cancel = button("cancel", "Cancel").ghost().disabled(false);
                vec![first, order(cancel, mcp::Order::Dismiss)]
            }
            None if server.sign_in && server.state == State::NeedsAuth => {
                let sign_in = mcp::Order::SignIn { server: name() };
                vec![order(button("sign-in", "Sign in"), sign_in)]
            }
            None if server.reconnect && server.state == State::Failed => {
                let reconnect = mcp::Order::Reconnect { server: name() };
                vec![order(button("reconnect", "Reconnect").outline(), reconnect)]
            }
            None => Vec::new(),
        }
    }

    /// The switch of a server, when it has one.
    fn server_switch(tray: &Tray, at: usize, server: &Server, cx: &Context<Self>) -> Option<Div> {
        let mcp = &tray.mcp;
        let signing = mcp
            .sign_in
            .as_ref()
            .is_some_and(|s| s.server == server.name);
        if !server.toggle || signing {
            return None;
        }
        // A switch that was just turned shows where it is turned to.
        let enabled = match &mcp.pending {
            Some(mcp::Order::Toggle {
                server: of,
                enabled,
            }) if *of == server.name => *enabled,
            _ => server.state != State::Disabled,
        };
        let (name, workbench) = (server.name.clone(), cx.weak_entity());
        let switch = Switch::new(("mcp-switch", at))
            .checked(enabled)
            .small()
            .disabled(mcp.pending.is_some())
            .on_click(move |enabled: &bool, _, cx| {
                let order = mcp::Order::Toggle {
                    server: name.clone(),
                    enabled: *enabled,
                };
                let _ = workbench.update(cx, |this, cx| this.order_server(order, cx));
            });
        Some(
            div()
                .debug_selector(move || format!("mcp-toggle-{at}"))
                .child(switch),
        )
    }

    fn server_row(tray: &Tray, at: usize, server: &Server, cx: &Context<Self>) -> Div {
        let mcp = &tray.mcp;
        let signing = mcp.sign_in.as_ref().filter(|s| s.server == server.name);
        let theme = cx.theme();
        let dot = match server.state {
            State::Connected => theme.success,
            State::NeedsAuth => theme.warning,
            State::Failed => theme.danger,
            _ => theme.muted_foreground.opacity(0.4),
        };
        let line = match signing {
            Some(sign_in) if !sign_in.callback => tr("Finish on the page that opened").to_owned(),
            Some(_) => tr("Waiting for your browser…").to_owned(),
            None => mcp::status_line(server),
        };
        let failed = server.state == State::Failed && signing.is_none();
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().size(px(7.)).rounded_full().bg(dot))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(shown_name(server))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if failed {
                        theme.danger
                    } else {
                        theme.muted_foreground
                    })
                    .child(SharedString::from(line)),
            )
            .children(Self::server_actions(tray, at, server, cx))
            .children(Self::server_switch(tray, at, server, cx));
        let refusal = mcp.failure.as_ref().filter(|(of, _)| *of == server.name);
        let refusal = refusal.map(|(_, said)| {
            if signing.is_some_and(|s| !s.callback) {
                tr("Sign-in isn’t finished yet. Finish it on the page that opened, then press Done.")
                    .to_owned()
            } else if said.is_empty() {
                tr("Couldn’t do that. Try again.").to_owned()
            } else {
                said.clone()
            }
        });
        div()
            .debug_selector(move || format!("mcp-server-{at}"))
            .flex()
            .flex_col()
            .child(row)
            .when_some(refusal, |row, said| {
                row.child(
                    div()
                        .pl_4()
                        .text_color(theme.danger)
                        .child(SharedString::from(said)),
                )
            })
    }

    /// The tray, while it is open.
    pub(super) fn mcp_tray(chat: &Chat, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let tray = chat.tray.open.then_some(&chat.tray)?;
        let theme = cx.theme();
        let counts = summary(&tray.mcp).into_iter().map(|(said, warns)| {
            div()
                .text_color(if warns {
                    theme.warning
                } else {
                    theme.muted_foreground
                })
                .child(format!("· {said}"))
        });
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("MCP servers")),
            )
            .children(counts)
            .child(div().flex_1())
            .child(
                Button::new("mcp-close")
                    .debug_selector(|| "mcp-close".to_owned())
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(tr("Close"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_mcp_tray(cx))),
            );
        // By where each was found, in the order of the first of each.
        let mut sources: Vec<Option<&str>> = Vec::new();
        for server in &tray.mcp.servers {
            if !sources.contains(&server.source.as_deref()) {
                sources.push(server.source.as_deref());
            }
        }
        let mut list = div()
            .id("mcp-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(208.))
            .overflow_y_scroll();
        for source in sources {
            list = list.children(source.map(|source| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(source_label(source))
            }));
            let found = tray.mcp.servers.iter().enumerate();
            let found = found.filter(|(_, server)| server.source.as_deref() == source);
            list = list.children(found.map(|(at, server)| Self::server_row(tray, at, server, cx)));
        }
        Some(
            div()
                .id("mcp-tray")
                .debug_selector(|| "mcp-tray".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(header)
                .child(list),
        )
    }
}
