// "Add to chat" follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/monaco/monaco-editor-input-bindings.ts
//   src/renderer/src/components/editor/contextual-copy/selection-copy.ts
//   src/renderer/src/components/terminal-pane/clipboard/terminal-pane-menu-copy-actions.ts
//   src/shared/native-chat/input/quotes/native-chat-quote-selection.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A selection of a file or of a terminal is quoted into the field of an agent, without being sent.

use std::ops::Range;

use gpui_kit::*;

use super::{Overlay, Workbench};
use crate::hidden_characters::{self, Around};
use crate::i18n::tr;

/// The text in a code block whose fence no run of backticks in it can close.
fn fenced(text: &str, language: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    let text = text.strip_suffix('\n').unwrap_or(text);
    format!("{fence}{language}\n{text}\n{fence}")
}

/// The selected part of a file as `path:start-end` and its lines.
pub(super) fn reference(path: &str, language: &str, text: &str, selected: Range<usize>) -> String {
    let line = |at: usize| text[..at].matches('\n').count() + 1;
    let start = line(selected.start);
    let mut end = line(selected.end);
    // Whole lines end at the start of the next one, which is not part of them.
    if end > start && text[..selected.end].ends_with('\n') {
        end -= 1;
    }
    let lines = if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    };
    let language = match language {
        "plaintext" => "",
        "typescript" => "ts",
        "javascript" => "js",
        other => other,
    };
    format!("{path}:{lines}\n{}", fenced(&text[selected], language))
}

/// The selected part of a file as Orca's Copy Context gives it.
pub(super) fn context(path: &str, language: &str, text: &str, selected: Range<usize>) -> String {
    let named = reference(path, language, text, selected);
    let (head, code) = named.split_once('\n').unwrap_or((&named, ""));
    let lines = head.rsplit_once(':').map_or("", |(_, lines)| lines);
    let line = if lines.contains('-') { "Lines" } else { "Line" };
    format!("File: {path}\n{line}: {lines}\n\n{code}")
}

/// What was selected in the terminal named `title`.
pub(super) fn terminal_reference(title: &str, selected: &str) -> String {
    format!("{title}\n{}", fenced(selected.trim_end(), ""))
}

/// The text as a quote of a chat.
fn quote(text: &str) -> String {
    let lines: Vec<String> = text
        .trim()
        .split(['\n', '\u{2028}', '\u{2029}'])
        .map(|line| {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    format!("{}\n\n", lines.join("\n"))
}

impl Workbench {
    /// Quote `text` into the field of the agent of this tab, or else of the first one of the workspace.
    pub(super) fn add_to_chat(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace();
        let agent = std::iter::once(workspace.current)
            .chain(0..workspace.tabs.len())
            .find(|&at| workspace.tabs.get(at).is_some_and(|t| t.agent.is_some()));
        let Some(at) = agent else {
            self.sidebar
                .report(tr("Start an agent in this workspace first").to_owned());
            return cx.notify();
        };
        let tab = &workspace.tabs[at];
        let (chats, pane) = (Self::can_chat(tab), self.agent_pane(tab));
        // Control characters of what was selected are not for a field or a terminal.
        let quote = quote(&orcxide_core::clean_prompt(text));
        let tab = tab.id;
        let front = self.tab().is_some_and(|front| front.id == tab);
        if !front || !matches!(self.overlay, None | Some(Overlay::Chat)) {
            self.show_tab(at, window, cx);
        }
        if chats && let Some(pane) = pane {
            self.show_chat_of(pane, window, cx);
            self.quote_field(&quote, window, cx);
        } else if let Some(pane) = pane.and_then(|pane| self.panes.get(&pane)) {
            // An agent without a chat is given it in its own field.
            if !pane.view.read(cx).paste_to(&self.reader(None), &quote) {
                self.sidebar.report(
                    tr("The agent cannot be given text without sending it right now").to_owned(),
                );
            }
        }
        cx.notify();
    }

    /// Quote `text` into the field of the chat in front.
    pub(super) fn quote_into_field(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quote_field(&quote(&orcxide_core::clean_prompt(text)), window, cx);
    }

    fn quote_field(&mut self, quote: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &mut self.chat else {
            return;
        };
        let (quote, removed) = hidden_characters::strip(quote, Around::default());
        chat.composer.report_hidden(removed);
        chat.composer.input.clone().update(cx, |input, cx| {
            let draft = input.value().trim_end().to_owned();
            let value = if draft.is_empty() {
                quote
            } else {
                format!("{draft}\n\n{quote}")
            };
            let end = value.len();
            input.set_value(value, window, cx);
            input.set_selected_range(end..end, cx);
            input.focus(window, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{context, fenced, quote, reference, terminal_reference};

    #[test]
    fn a_selection_is_named_by_its_lines_and_quoted() {
        let text = "one\ntwo\nthree\n";
        assert_eq!(
            reference("src/a.ts", "typescript", text, 4..14),
            "src/a.ts:2-3\n```ts\ntwo\nthree\n```"
        );
        assert_eq!(
            reference("a", "plaintext", text, 0..3),
            "a:1\n```\none\n```"
        );
        assert_eq!(fenced("```\n", ""), "````\n```\n````");
        assert_eq!(terminal_reference("zsh", "ls  \n\n"), "zsh\n```\nls\n```");
        assert_eq!(
            context("a", "plaintext", text, 0..3),
            "File: a\nLine: 1\n\n```\none\n```"
        );
        assert_eq!(quote("a\r\n\nb\n"), "> a\n>\n> b\n\n");
    }
}
