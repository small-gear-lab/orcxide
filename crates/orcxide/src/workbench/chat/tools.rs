// The rows of the tools in a chat, their words and the card of the changes follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/tools/lines/NativeChatToolLine.tsx
//   src/renderer/src/components/native-chat/tools/lines/native-chat-tool-line-label.ts
//   src/renderer/src/components/native-chat/tools/diffs/NativeChatDiffCard.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A call of a tool in the chat: one line, which opens to the output, or to the changes it makes to files.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{EditKind, EditLine, FileEdit, Message, ToolCall};

use super::Chat;
use crate::i18n::tr;
use crate::workbench::Workbench;

/// What a row says was done: while it runs, once it answered, and when it failed.
fn words(name: &str) -> Option<[&'static str; 3]> {
    Some(match name {
        "Bash" | "shell" | "exec_command" | "shell_command" => ["Running", "Ran", "Ran"],
        "Read" => ["Reading", "Read", "Tried to read"],
        "Edit" | "MultiEdit" | "apply_patch" => ["Editing", "Edited", "Tried to edit"],
        "Write" => ["Editing", "Added", "Tried to edit"],
        "Grep" | "Glob" => ["Searching", "Searched", "Tried to search"],
        "LS" => ["Listing", "Listed", "Tried to list"],
        "WebFetch" => ["Fetching", "Fetched", "Tried to fetch"],
        "WebSearch" | "web_search" => [
            "Searching the web",
            "Searched the web",
            "Tried to search the web",
        ],
        _ => return None,
    })
}

/// The line of a call: what was done, and to what.
fn title(message: &Message) -> String {
    let Some(call) = &message.call else {
        return message.text.clone();
    };
    let target = message.text.strip_prefix(&call.name).unwrap_or_default();
    let verb = words(&call.name).map_or(call.name.as_str(), |[running, done, tried]| {
        tr(match &call.output {
            None => running,
            Some(_) if call.failed => tried,
            Some(_) => done,
        })
    });
    format!("{verb}{target}")
}

/// Whether opening the row shows anything.
fn has_detail(call: &ToolCall) -> bool {
    !call.files.is_empty()
        || call.output.as_ref().is_some_and(|o| !o.trim().is_empty())
        || call.command.as_ref().is_some_and(|c| c.contains('\n'))
}

pub(super) fn change_card(file: &FileEdit, cx: &App) -> Div {
    let theme = cx.theme();
    let kind = match file.change {
        EditKind::Added => "Added",
        EditKind::Edited => "Edited",
        EditKind::Deleted => "Deleted",
    };
    let (added, removed) = file.counts();
    let lines = file.lines.iter().map(|line| {
        let (mark, text, shade) = match line {
            EditLine::Same(text) => (" ", text.as_str(), None),
            EditLine::Added(text) => ("+", text.as_str(), Some(theme.success.opacity(0.15))),
            EditLine::Removed(text) => ("-", text.as_str(), Some(theme.danger.opacity(0.15))),
            EditLine::Gap => ("⋯", tr("Lines not shown"), None),
        };
        div()
            .flex()
            .gap_2()
            .px_2()
            .when_some(shade, Styled::bg)
            .child(mark)
            .child(text.to_owned())
    });
    div()
        .flex()
        .flex_col()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .child(
            div()
                .flex()
                .gap_2()
                .px_2()
                .py_0p5()
                .child(format!("{} {}", tr(kind), file.path))
                .child(div().text_color(theme.success).child(format!("+{added}")))
                .child(div().text_color(theme.danger).child(format!("−{removed}"))),
        )
        .child(
            div()
                .font_family(theme.mono_font_family.clone())
                .flex()
                .flex_col()
                .children(lines),
        )
        .children(
            file.cut
                .then(|| div().px_2().opacity(0.6).child(tr("Diff truncated"))),
        )
}

/// What the row opens to.
fn detail(key: &str, call: &ToolCall, cx: &App) -> Div {
    let theme = cx.theme();
    let text = |id: &'static str, text: &str, failed: bool| {
        div()
            .id(ElementId::Name(format!("{id}-{key}").into()))
            .max_h(px(256.))
            .overflow_y_scroll()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .font_family(theme.mono_font_family.clone())
            .when(failed, |text| text.text_color(theme.danger))
            .child(text.to_owned())
    };
    let command = call.command.as_ref().filter(|c| c.contains('\n'));
    // Of an edit that went well, the changes say all.
    let output = call
        .output
        .as_ref()
        .filter(|o| !o.trim().is_empty() && (call.failed || call.files.is_empty()));
    div()
        .debug_selector(|| "tool-detail".to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .pl_4()
        .children(command.map(|command| text("command", command, false)))
        .children(call.files.iter().map(|file| change_card(file, cx)))
        .children(output.map(|output| text("output", output, call.failed)))
}

impl Workbench {
    pub(super) fn tool_row(
        chat: &Chat,
        index: usize,
        message: &Message,
        cx: &Context<Self>,
    ) -> AnyElement {
        let call = message.call.as_deref().filter(|call| has_detail(call));
        let key = call
            .map(|call| call.id.clone())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| index.to_string());
        let open = call.filter(|_| chat.opened.contains(&key));
        let failed = message.call.as_ref().is_some_and(|call| call.failed);
        let mark = match (call, open) {
            (Some(_), Some(_)) => "▾",
            _ => "▸",
        };
        let toggled = key.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .id(("tool", index))
                    .debug_selector(move || format!("tool-{index}"))
                    .flex()
                    .gap_1()
                    .when(failed, |row| row.text_color(cx.theme().danger))
                    .when(!failed, |row| row.opacity(0.6))
                    .child(mark)
                    .child(div().min_w_0().truncate().child(title(message)))
                    .when(call.is_some(), |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(chat) = &mut this.chat else {
                                    return;
                                };
                                if !chat.opened.remove(&toggled) {
                                    chat.opened.insert(toggled.clone());
                                }
                                cx.notify();
                            }))
                    }),
            )
            .children(open.map(|call| detail(&key, call, cx)))
            .into_any_element()
    }
}
