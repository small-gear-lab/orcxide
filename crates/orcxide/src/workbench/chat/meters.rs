// The ring of the context and the card of a usage limit, their words and what the agent is sent to go on follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/usage/NativeChatContextUsageRing.tsx
//   src/renderer/src/components/native-chat/usage/NativeChatUsageLimitCard.tsx
//   src/renderer/src/components/native-chat/usage/native-chat-usage-limit-row-words.ts
//   src/shared/native-chat/transcript/continuation/native-chat-usage-limit-cut.ts
//   src/shared/native-chat/native-chat-context-usage-summary.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How full the context is, and what to do about a usage limit.

use crate::workbench::agent_input::{Kept, MESSAGE_NOT_SENT};
use std::time::Duration;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use orcxide_core::Context as Used;

use super::Chat;
use crate::i18n::{tr, trf};
use crate::workbench::composer::{AFTER_PASTE, Written};
use crate::workbench::settings::Section;
use crate::workbench::{Id, Workbench};

/// What the agent is sent to go on after a limit, in Orca's words.
const CONTINUE: &str = "Continue where you left off. Retry with the same models you were using, including for subagents.";

pub(super) fn tokens(count: u64) -> String {
    let short = |tenths: u64, unit: &str| {
        if tenths.is_multiple_of(10) {
            format!("{}{unit}", tenths / 10)
        } else {
            format!("{}.{}{unit}", tenths / 10, tenths % 10)
        }
    };
    // Compared after rounding, so 999,960 reads `1M` rather than `1000k`.
    if (count + 50) / 100 >= 10_000 {
        short((count + 50_000) / 100_000, "M")
    } else if count >= 1_000 {
        short((count + 50) / 100, "k")
    } else {
        count.to_string()
    }
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

/// A time of day, with the day when it is not today.
pub(in crate::workbench) fn clock(at: i64) -> String {
    let Ok(at) = Timestamp::from_second(at) else {
        return String::new();
    };
    let at = ZonedDateTime::new(at, TimeZone::system());
    if at.date() == ZonedDateTime::now().date() {
        crate::dates::time(at.datetime())
    } else {
        crate::dates::day_time(at.datetime())
    }
}

/// The ring of the context used, with the numbers under the pointer.
pub(super) fn ring(used: Used, reported: bool, cx: &App) -> impl IntoElement + use<> {
    let percent = used.percentage();
    let mut said = trf(
        "Context {} of {} tokens, {}% used",
        &[
            &tokens(used.used),
            &tokens(used.window),
            &percent.to_string(),
        ],
    );
    if !reported {
        said.push('\n');
        said.push_str(tr("Estimated from the last response."));
    }
    if used.assumed {
        said.push('\n');
        said.push_str(tr("The size of the window is assumed."));
    }
    let said = SharedString::from(said);
    let filled = u16::try_from(percent.min(100)).map_or(100.0, f32::from);
    div()
        .id("context-ring")
        .debug_selector(|| "context-ring".to_owned())
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        // Red says that the window is nearly spent.
        .when(percent >= 90, |ring| ring.text_color(cx.theme().danger))
        .child(
            ProgressCircle::new("context-used")
                .value(filled)
                .xsmall()
                .when(percent >= 90, |circle| circle.color(cx.theme().danger)),
        )
        .child(format!("{percent}%"))
        .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
}

impl Workbench {
    fn send_continue(&mut self, pane: Id, cx: &mut Context<Self>) {
        let Some(chat) = self.chat_in(pane) else {
            return;
        };
        let kind = chat.kind().to_owned();
        if !self.agent_reads(pane, Some(&kind), cx) {
            self.say_not_sent(pane, MESSAGE_NOT_SENT, cx);
            return;
        }
        let writes = vec![
            (Duration::ZERO, Written::Paste(CONTINUE.to_owned())),
            (AFTER_PASTE, Written::Keys(b"\r".to_vec())),
        ];
        self.write_to(pane, &kind, writes, Kept::Nothing, cx);
    }

    /// The accounts the chat can go on under, or the way to add one where there is only the usual sign-in.
    fn account_button(
        &self,
        chat: &Chat,
        button: &impl Fn(&'static str, &'static str) -> Button,
        cx: &Context<Self>,
    ) -> AnyElement {
        let agent = if chat.kind() == "codex" {
            "codex"
        } else {
            "claude"
        };
        let pane = chat.pane;
        let accounts = self.agents.accounts.iter().filter(|a| a.agent == agent);
        let names: Vec<String> = accounts.map(|a| a.name.clone()).collect();
        if names.is_empty() {
            return button("limit-account", "Add account…")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings_at(Section::Accounts, window, cx);
                }))
                .into_any_element();
        }
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let mut tabs = tabs.filter(|tab| self.agent_pane(tab) == Some(pane));
        let current =
            tabs.find_map(|tab| Some(tab.agent.as_deref()?.split_once(':')?.1.to_owned()));
        let workbench = cx.weak_entity();
        button("limit-account", "Switch account")
            .dropdown_menu(move |mut menu, _, _| {
                let usual = std::iter::once(None);
                for name in usual.chain(names.iter().cloned().map(Some)) {
                    let label = name
                        .clone()
                        .unwrap_or_else(|| tr("System default").to_owned());
                    let item = PopupMenuItem::new(label).checked(name == current);
                    let workbench = workbench.clone();
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.switch_chat_account(pane, agent, name.as_deref(), window, cx);
                        });
                    }));
                }
                let workbench = workbench.clone();
                let manage = PopupMenuItem::new(tr("Manage Accounts…"));
                menu.separator().item(manage.on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.open_settings_at(Section::Accounts, window, cx);
                    });
                }))
            })
            .into_any_element()
    }

    /// The card of the limit the chat ran into.
    pub(super) fn limit_card(&self, chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        let limit = chat.spent?;
        let pane = chat.pane;
        // When the chat goes on by itself, where it is to.
        let waiting = self.limit_resumption(pane);
        // Claude Code does not record the reset: the watcher knows it from the usage of the account.
        let resets = limit
            .resets
            .or_else(|| waiting.and_then(|(at, _)| i64::try_from(at).ok()));
        let over = resets.is_none_or(|at| at <= now());
        let title = match resets {
            Some(at) if at <= now() => {
                let agent = if chat.kind() == "codex" {
                    "Codex"
                } else {
                    "Claude"
                };
                trf("{} can continue now", &[agent])
            }
            _ => tr("Account limit hit").to_owned(),
        };
        let mut said = resets.map_or_else(
            || tr("Reset time unknown.").to_owned(),
            |at| trf("Back at {}", &[&clock(at)]),
        );
        if let Some((at, false)) = waiting.filter(|_| !over) {
            let at = i64::try_from(at).unwrap_or(i64::MAX);
            said = format!("{said} · {}", trf("Auto at {}", &[&clock(at)]));
        }
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .outline()
                .xsmall()
                .label(tr(label))
        };
        let toggle = waiting.filter(|_| !over).map(|(_, refused)| {
            let label = if refused {
                "Continue automatically"
            } else {
                "Don't auto-continue"
            };
            button("limit-auto", label).on_click(cx.listener(move |this, _, _, cx| {
                this.refuse_resumption(pane, !refused);
                cx.notify();
            }))
        });
        let go_on = over.then(|| {
            button("limit-continue", "Continue").on_click(cx.listener(move |this, _, _, cx| {
                this.send_continue(pane, cx);
            }))
        });
        Some(
            div()
                .debug_selector(|| "limit-card".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .child(div().font_weight(FontWeight::BOLD).child(title))
                .child(div().opacity(0.7).child(said))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .when_some(go_on, ParentElement::child)
                        .when_some(toggle, ParentElement::child)
                        .child(self.account_button(chat, &button, cx))
                        .child(button("limit-hand-off", "Hand off to agent").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.hand_off_pane(pane, window, cx);
                            }),
                        )),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_of_tokens_are_short() {
        let said = [950, 1_000, 45_250, 999_960, 1_500_000].map(super::tokens);
        assert_eq!(said, ["950", "1k", "45.3k", "1M", "1.5M"]);
    }
}
