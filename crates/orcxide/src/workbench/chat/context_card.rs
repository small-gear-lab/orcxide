// The ring of the context of a structured chat and its breakdown follow Orca (https://github.com/stablyai/orca),
// commit ff0a65441080:
//   src/renderer/src/components/native-chat/usage/NativeChatContextUsageRing.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What fills the context of a structured chat, as its agent reports it.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::Context;

use super::Chat;
use super::meters::{ring, tokens};
use crate::i18n::tr;
use crate::structured::context::{Category, Group, Report};
use crate::workbench::Workbench;

/// The colours of the parts that have one of their own, by their ids.
const COLOURS: [(&str, u32); 8] = [
    ("messages", 0x003b_82f6),
    ("system_tools", 0x008b_5cf6),
    ("skills", 0x0014_b8a6),
    ("memory_files", 0x00f5_9e0b),
    ("custom_agents", 0x00ec_4899),
    ("system_prompt", 0x0063_66f1),
    ("mcp_tools", 0x0022_c55e),
    ("mcp_instructions", 0x000e_a5e9),
];

fn label(part: &Category) -> String {
    let known = match part.known() {
        Some("system_prompt") => "System prompt",
        Some("system_tools" | "system_tools_deferred") => "System tools",
        Some("mcp_tools" | "mcp_tools_deferred") => "MCP tools",
        Some("mcp_instructions") => "MCP instructions",
        Some("custom_agents") => "Custom agents",
        Some("memory_files") => "Memory files",
        Some("skills") => "Skills",
        Some("messages") => "Messages",
        Some("autocompact_buffer") => "Autocompact buffer",
        Some("compact_buffer") => "Compact buffer",
        Some("free_space") => "Free space",
        _ => return part.name.clone(),
    };
    tr(known).to_owned()
}

fn colour(part: &Category, cx: &App) -> Hsla {
    let found = COLOURS.iter().find(|(id, _)| part.known() == Some(id));
    match (part.group(), found) {
        (Group::Free, _) => cx.theme().muted,
        (Group::Reserved, _) => cx.theme().muted_foreground.opacity(0.5),
        (_, Some(&(_, colour))) => rgb(colour).into(),
        _ => cx.theme().muted_foreground,
    }
}

/// The share of the window that `count` is, in tenths of a percent.
fn share(count: u64, window: u64) -> String {
    let tenths = (count.saturating_mul(1000) + window / 2)
        .checked_div(window)
        .unwrap_or_default();
    if tenths.is_multiple_of(10) {
        format!("{}%", tenths / 10)
    } else {
        format!("{}.{}%", tenths / 10, tenths % 10)
    }
}

fn row(part: &Category, window: u64, cx: &App) -> Div {
    let value = if part.group() == Group::Deferred {
        tokens(part.tokens)
    } else {
        share(part.tokens, window)
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .when(part.group() != Group::Used, |row| {
            row.text_color(cx.theme().muted_foreground)
        })
        .when(part.group() != Group::Deferred, |row| {
            row.child(div().size_2().bg(colour(part, cx)))
        })
        .child(div().flex_1().min_w_0().truncate().child(label(part)))
        .child(value)
}

fn card(report: &Report, cx: &App) -> Div {
    let theme = cx.theme();
    let window = report.window;
    let mut parts: Vec<&Category> = report.categories.iter().collect();
    parts.sort_by_key(|part| (part.group(), u64::MAX - part.tokens));
    let width = |count: u64| {
        let share = count.saturating_mul(1000) / window.max(1);
        relative(f32::from(u16::try_from(share.min(1000)).unwrap_or(1000)) / 1000.)
    };
    let used = parts.iter().filter(|part| part.group() == Group::Used);
    let mut bar = div()
        .flex()
        .h_2()
        .w_full()
        .overflow_hidden()
        .rounded_sm()
        .bg(theme.muted);
    if parts.is_empty() {
        bar = bar.child(div().h_full().w(width(report.used)).bg(theme.primary));
    }
    bar = bar.children(used.map(|part| div().h_full().w(width(part.tokens)).bg(colour(part, cx))));
    let listed = parts.iter().filter(|part| part.group() != Group::Deferred);
    let deferred: Vec<_> = parts
        .iter()
        .filter(|part| part.group() == Group::Deferred)
        .collect();
    div()
        .debug_selector(|| "context-card".to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .w_full()
        .max_w(rems(24.))
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Context")),
                )
                .child(format!("{} / {}", tokens(report.used), tokens(window)))
                .child(format!("{}%", report.percentage())),
        )
        .child(bar)
        .children(listed.map(|part| row(part, window, cx)))
        .when(!deferred.is_empty(), |card| {
            card.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(tr("On demand, not counted")),
            )
            .children(deferred.into_iter().map(|part| row(part, window, cx)))
        })
}

/// What the agent reports of the context, and whether its parts are shown.
#[derive(Default)]
pub(super) struct Card {
    pub(super) report: Option<Report>,
    open: bool,
}

impl Workbench {
    fn toggle_context_card(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if let Some(chat) = &mut self.chat {
            chat.card.open = !chat.card.open;
        }
        cx.notify();
    }

    /// The ring of the context: from the report of the agent where it gives one, which opens its breakdown.
    pub(super) fn context_meter(chat: &Chat, cx: &gpui_kit::Context<Self>) -> Option<AnyElement> {
        let Some(report) = &chat.card.report else {
            return chat
                .context
                .map(|used| ring(used, false, cx).into_any_element());
        };
        let used = Context {
            used: report.used,
            window: report.window.max(1),
            assumed: false,
        };
        Some(
            div()
                .id("context-report")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_context_card(cx)))
                .child(ring(used, true, cx))
                .into_any_element(),
        )
    }

    /// The breakdown, while it is open.
    pub(super) fn context_card(chat: &Chat, cx: &App) -> Option<Div> {
        let report = chat.card.report.as_ref().filter(|_| chat.card.open)?;
        Some(card(report, cx))
    }
}
