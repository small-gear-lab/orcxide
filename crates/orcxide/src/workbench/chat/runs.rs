// Folding a run of calls into one line and summing what a turn changed follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/shared/native-chat/tools/native-chat-tool-run-sentence.ts
//   src/shared/native-chat/tools/native-chat-tool-icon.ts
//   src/shared/native-chat/tools/native-chat-turn-diffs.ts
//   src/renderer/src/components/native-chat/tools/diffs/NativeChatTurnDiffRollup.tsx
//   src/renderer/src/components/native-chat/tools/pull-requests/NativeChatOpenedPullRequestCard.tsx (commit 7873f6ff7)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Runs of calls folded into one line, and the changes of each turn at its end.

use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{FileEdit, Message, ToolCall as Call};

use super::turns::Folds;
use super::{Chat, link_card, opened, started, tools};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

/// How many changed files a turn shows before the rest are asked for.
const SHOWN_FILES: usize = 5;

/// What the calls of a kind are called: one of them and several, settled and running.
fn clause(name: &str) -> [&'static str; 4] {
    match name {
        "Read" | "read_file" | "view_file" => [
            "Read 1 file",
            "Read {} files",
            "Reading 1 file",
            "Reading {} files",
        ],
        "Grep" | "Glob" => [
            "Searched 1 time",
            "Searched {} times",
            "Searching 1 time",
            "Searching {} times",
        ],
        "LS" | "list_dir" => [
            "Listed 1 directory",
            "Listed {} directories",
            "Listing 1 directory",
            "Listing {} directories",
        ],
        "Bash" | "shell" | "exec_command" | "shell_command" | "exec" | "local_shell" => [
            "Ran 1 command",
            "Ran {} commands",
            "Running 1 command",
            "Running {} commands",
        ],
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "apply_patch" => [
            "Edited 1 file",
            "Edited {} files",
            "Editing 1 file",
            "Editing {} files",
        ],
        "WebFetch" | "WebSearch" | "web_search" => [
            "Searched the web 1 time",
            "Searched the web {} times",
            "Searching the web 1 time",
            "Searching the web {} times",
        ],
        "Task" | "Agent" => [
            "Ran 1 agent",
            "Ran {} agents",
            "Running 1 agent",
            "Running {} agents",
        ],
        "TodoWrite" | "update_plan" => [
            "Updated the plan",
            "Updated the plan {} times",
            "Updating the plan",
            "Updating the plan {} times",
        ],
        name if name.starts_with("mcp__") => [
            "Used 1 integration",
            "Used {} integrations",
            "Using 1 integration",
            "Using {} integrations",
        ],
        _ => [
            "Used 1 tool",
            "Used {} tools",
            "Using 1 tool",
            "Using {} tools",
        ],
    }
}

/// The verbs of the browser among the commands of `orcxide`, as Orca's `ORCA_BROWSER_CLI_COMMAND_KEYS`; `browser` is
/// the older way in. Ported from Orca (<https://github.com/stablyai/orca>), commit 4215ecffe:
///   src/shared/browser/automation/orca-browser-cli-commands.ts
/// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
const BROWSER_VERBS: &str = "browser|snapshot|screenshot|goto|back|reload|forward|eval|scroll|wait|pdf|\
    full-screenshot|click|dblclick|fill|type|select|check|uncheck|focus|clear|select-all|keypress|hover|drag|upload|\
    scrollintoview|get|is|inserttext|mouse|find|download|highlight|open-url|tab list|tab show|tab annotations|\
    tab current|tab switch|tab create|tab close|tab profile|exec|cookie|intercept|capture|console|network|viewport|\
    geolocation|set|clipboard|dialog|storage|extension";

/// Whether `call` is a shell command that drives the browser through the program's own commands.
pub(super) fn browses(call: &Call) -> bool {
    let Some(command) = call.command.as_deref().filter(|c| c.contains("orc")) else {
        return false;
    };
    let words = started::words(command);
    words.split(|word| word == ";").any(|invocation| {
        let mut words = invocation.iter().map(String::as_str);
        // What sets a variable for the command stands before its name.
        let program = words.find(|word| !word.contains('='));
        let name = program.and_then(|p| p.rsplit('/').next());
        if !matches!(name, Some("orcxide" | "orca")) {
            return false;
        }
        let said: Vec<&str> = words.filter(|word| *word != "--json").collect();
        BROWSER_VERBS.split('|').any(|verb| {
            let verb: Vec<&str> = verb.split(' ').collect();
            said.starts_with(&verb)
        })
    })
}

/// The page that the newest of these calls named with `--page`.
pub(super) fn named_page<'a>(calls: impl DoubleEndedIterator<Item = &'a Call>) -> Option<String> {
    calls.rev().filter(|call| browses(call)).find_map(|call| {
        let words = started::words(call.command.as_deref()?);
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if word == "--page" {
                return words.next().cloned();
            }
            if let Some(page) = word.strip_prefix("--page=") {
                return Some(page.to_owned());
            }
        }
        None
    })
}

/// The one line a run reads as, its kinds of calls in the order they first came.
fn sentence(calls: &[Message], live: bool) -> String {
    let mut counts: Vec<([&'static str; 4], usize)> = Vec::new();
    for call in calls.iter().filter_map(|message| message.call.as_deref()) {
        let clause = if browses(call) {
            [
                "Used the browser",
                "Used the browser {} times",
                "Using the browser",
                "Using the browser {} times",
            ]
        } else {
            clause(&call.name)
        };
        match counts.iter_mut().find(|(known, _)| *known == clause) {
            Some((_, count)) => *count += 1,
            None => counts.push((clause, 1)),
        }
    }
    let mut said = counts.into_iter().enumerate().map(|(at, (clause, count))| {
        let [one, many] = if live {
            [clause[2], clause[3]]
        } else {
            [clause[0], clause[1]]
        };
        let text = if count == 1 {
            tr(one).to_owned()
        } else {
            trf(many, &[&count.to_string()])
        };
        if at == 0 { text } else { continued(&text) }
    });
    let mut all: Vec<String> = said.by_ref().collect();
    let Some(last) = all.pop() else {
        return String::new();
    };
    match all.as_slice() {
        [] => last,
        [first] => trf("{} and {}", &[first, &last]),
        leading => trf("{}, and {}", &[&leading.join(tr(", ")), &last]),
    }
}

/// A clause in the middle of a sentence begins in lower case in the languages that write it so.
fn continued(clause: &str) -> String {
    use crate::i18n::Language;
    if !matches!(
        crate::i18n::language(),
        Language::English
            | Language::Spanish
            | Language::French
            | Language::Portuguese
            | Language::Russian
            | Language::Turkish
    ) {
        return clause.to_owned();
    }
    let mut letters = clause.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(letters).collect()
    })
}

/// A call that changed the task list: its card is shown in place.
fn lists(message: &Message) -> bool {
    message
        .call
        .as_ref()
        .is_some_and(|call| call.plan.is_some())
}

/// The end of the run of calls that begins at `start`, when it folds: two calls or more.
pub(super) fn run_from(messages: &[Message], start: usize) -> Option<usize> {
    // A sub-agent is shown in its place, not folded away.
    let calls = |message: &Message| {
        let alone = lists(message)
            || message
                .call
                .as_ref()
                .is_some_and(|c| c.subagent.is_some() || started::given(c).is_some());
        message.tool && message.call.is_some() && !alone
    };
    let end = start + messages[start..].iter().take_while(|m| calls(m)).count();
    (end - start >= 2).then_some(end)
}

/// How many calls of the run from `start` to `end` failed, and how many a stop cut short, which are not counted as
/// failures. As Orca's `nativeChatToolRunOutcome`: src/shared/native-chat/tools/native-chat-tool-run-outcome.ts at
/// commit 4215ecffe, Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
fn outcome(messages: &[Message], start: usize, end: usize) -> (usize, usize) {
    let stopped = messages[end..]
        .iter()
        .take_while(|m| !(m.said() && m.from_user))
        .any(|m| m.aside == Some(orcxide_core::Aside::Interrupted));
    let mut counts = (0, 0);
    for call in messages[start..end]
        .iter()
        .filter_map(|m| m.call.as_deref())
    {
        let cut = stopped
            && call
                .output
                .as_deref()
                .is_none_or(|said| said.starts_with("[Request interrupted by user"));
        if cut {
            counts.1 += 1;
        } else if call.failed {
            counts.0 += 1;
        }
    }
    counts
}

/// The mark of those counts after the sentence of a run; none when all went well.
fn counted((failed, interrupted): (usize, usize)) -> Option<String> {
    let marks = [(failed, "{} failed"), (interrupted, "{} interrupted")];
    let said: Vec<String> = marks
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, words)| trf(words, &[&count.to_string()]))
        .collect();
    (!said.is_empty()).then(|| format!("· {}", said.join(tr(", "))))
}

/// What is shown as one row of the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    One(usize),
    /// The calls from the first to before the second.
    Run(usize, usize),
    /// The changes of the turn that ends before this message.
    Changes(usize),
    /// The pull requests opened by the turn that ends before this message.
    Opened(usize),
    /// Calls in a row that each changed the task list, shown as one card.
    Plan(usize, usize),
    /// Updates of a bot's chat that follow each other, from the first to the last.
    Updates(usize, usize),
}

impl Row {
    /// The message after the last one of the row; none for what sums up a turn.
    pub(super) const fn end(self) -> Option<usize> {
        match self {
            Self::One(at) => Some(at + 1),
            Self::Run(_, end) | Self::Plan(_, end) => Some(end),
            Self::Updates(_, last) => Some(last + 1),
            Self::Changes(_) | Self::Opened(_) => None,
        }
    }
}

/// The rows of these messages, in their order, without those that are folded away.
pub(super) fn rows(messages: &[Message], working: bool, folds: &Folds) -> Vec<Row> {
    let folded = &folds.hidden;
    let mut rows = Vec::new();
    let mut index = 0;
    while index < messages.len() {
        let lists = messages[index..].iter().take_while(|m| lists(m)).count();
        let run = run_from(messages, index);
        let (row, end) = if lists > 0 {
            (Row::Plan(index, index + lists), index + lists)
        } else {
            let row = run.map_or(Row::One(index), |end| Row::Run(index, end));
            (row, run.unwrap_or(index + 1))
        };
        if (index..end).any(|message| !folded.contains(&message)) {
            rows.push(row);
        }
        index = end;
        if turn_ends(messages, index - 1, working) {
            let began = turn_start(messages, index).unwrap_or_default();
            if !changes(&messages[began..index]).is_empty() {
                rows.push(Row::Changes(index));
            }
            if !opened::opened(&messages[began..index]).is_empty() {
                rows.push(Row::Opened(index));
            }
        }
    }
    grouped(rows, &folds.updates)
}

/// `rows` with the updates that follow each other as one.
fn grouped(rows: Vec<Row>, updates: &HashSet<usize>) -> Vec<Row> {
    let mut grouped: Vec<Row> = Vec::new();
    for row in rows {
        let update = match row {
            Row::One(at) if updates.contains(&at) => Some(at),
            _ => None,
        };
        match (grouped.last_mut(), update) {
            (Some(last @ &mut Row::One(first)), Some(at)) if updates.contains(&first) => {
                *last = Row::Updates(first, at);
            }
            (Some(Row::Updates(_, end)), Some(at)) => *end = at,
            _ => grouped.push(row),
        }
    }
    grouped
}

/// The row that holds the message, or the first after it where the message is folded away.
pub(super) fn row_of(messages: &[Message], working: bool, folds: &Folds, message: usize) -> usize {
    rows(messages, working, folds)
        .iter()
        .position(|row| row.end().is_some_and(|end| message < end))
        .unwrap_or_default()
}

/// A file a turn changed, with every edit of it.
#[derive(Debug, Default)]
pub(super) struct Changed<'a> {
    pub path: &'a str,
    pub added: usize,
    pub removed: usize,
    pub cut: bool,
    pub deleted: bool,
    pub edits: Vec<&'a FileEdit>,
}

/// The files the calls of these messages changed. A call that failed or has not answered changed nothing that is known.
pub(super) fn changes(messages: &[Message]) -> Vec<Changed<'_>> {
    let mut files: Vec<Changed> = Vec::new();
    let done = messages
        .iter()
        .filter_map(|message| message.call.as_deref())
        .filter(|call| call.output.is_some() && !call.failed);
    for edit in done.flat_map(|call| &call.files) {
        let at = files.iter().position(|file| file.path == edit.path);
        let file = if let Some(at) = at {
            &mut files[at]
        } else {
            files.push(Changed {
                path: &edit.path,
                ..Changed::default()
            });
            let last = files.len() - 1;
            &mut files[last]
        };
        let (added, removed) = edit.counts();
        file.added += added;
        file.removed += removed;
        file.cut |= edit.cut;
        file.deleted = edit.change == orcxide_core::EditKind::Deleted;
        file.edits.push(edit);
    }
    files
}

/// Where the turn that ends before `end` began.
pub(super) fn turn_start(messages: &[Message], end: usize) -> Option<usize> {
    messages[..end]
        .iter()
        .rposition(|message| message.said() && message.from_user)
}

/// Whether a turn ends here: before what the user says next, or at the end of a conversation that is at rest.
pub(super) fn turn_ends(messages: &[Message], index: usize, working: bool) -> bool {
    messages
        .get(index + 1)
        .map_or(!working, |next| next.said() && next.from_user)
}

impl Workbench {
    /// The button that shows the browser an agent drives, after what it did with it.
    pub(super) fn show_browser_button(at: usize, page: Option<String>, cx: &Context<Self>) -> Div {
        div()
            .flex_none()
            .debug_selector(move || format!("show-browser-{at}"))
            .child(
                Button::new(("show-browser", at))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Globe)
                    .label(tr("Show"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // The line under the button opens the run.
                        cx.stop_propagation();
                        this.show_browser_page(page.clone(), window, cx);
                    })),
            )
    }

    /// The row of a call that is not folded into a run, with the button when it drove the browser.
    pub(super) fn with_browser_button(
        at: usize,
        message: &Message,
        row: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(call) = message.call.as_deref().filter(|call| browses(call)) else {
            return row;
        };
        let page = named_page(std::iter::once(call));
        div()
            .flex()
            .items_start()
            .gap_1()
            .child(div().flex_1().min_w_0().child(row))
            .child(Self::show_browser_button(at, page, cx))
            .into_any_element()
    }

    /// The line of a run, and its calls while it is open.
    pub(super) fn run_row(
        chat: &Chat,
        start: usize,
        end: usize,
        working: bool,
        found: Option<usize>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let calls = &chat.messages[start..end];
        let first = calls[0].call.as_deref().map(|call| call.id.as_str());
        let key = format!(
            "run-{}",
            first.filter(|id| !id.is_empty()).unwrap_or_default()
        );
        let open = chat.opened.contains(&key) || found.is_some_and(|at| (start..end).contains(&at));
        let live = working
            && end == chat.messages.len()
            && calls
                .iter()
                .any(|m| m.call.as_ref().is_some_and(|c| c.output.is_none()));
        let marks = counted(outcome(&chat.messages, start, end));
        let browsed = calls.iter().all(|m| m.call.as_deref().is_some_and(browses));
        let head = div()
            .id(("run", start))
            .debug_selector(move || format!("run-{start}"))
            .flex()
            .gap_1()
            .opacity(0.6)
            .cursor_pointer()
            .child(if open { "▾" } else { "▸" })
            .child(div().min_w_0().truncate().child(sentence(calls, live)))
            .children(marks.map(|marks| {
                div()
                    .debug_selector(move || format!("run-counts-{start}"))
                    .flex_none()
                    .child(marks)
            }))
            .children(browsed.then(|| {
                let page = named_page(calls.iter().filter_map(|m| m.call.as_deref()));
                Self::show_browser_button(start, page, cx)
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
        let members = open.then(|| {
            let rows = (start..end).map(|at| {
                let row = Self::tool_row(chat, at, &chat.messages[at], cx);
                div()
                    .rounded_md()
                    .when(found == Some(at), |row| {
                        row.debug_selector(move || format!("found-{at}"))
                            .bg(cx.theme().accent)
                    })
                    .child(row)
            });
            div().flex().flex_col().gap_1().pl_4().children(rows)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .children(members)
            .into_any_element()
    }

    /// The pull requests that a turn opened, when the setting shows them.
    pub(super) fn turn_pulls(
        chat: &Chat,
        end: usize,
        asking: Option<&link_card::Asking>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(asking) = asking else {
            return div().into_any_element();
        };
        let began = turn_start(&chat.messages, end).unwrap_or_default();
        let found = opened::opened(&chat.messages[began..end]);
        let change = opened::last_change(&chat.messages).unwrap_or_default();
        let alone = found.len() == 1;
        let head = (!alone)
            .then(|| div().child(trf("Opened {} pull requests", &[&found.len().to_string()])));
        let lines = found
            .into_iter()
            .enumerate()
            .map(|(at, address)| link_card::PullLine {
                at: (end, at),
                address,
                change: change.to_owned(),
                asking: asking.clone(),
                alone,
                opens: Self::link_opener(cx),
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .children(head)
            .children(lines)
            .into_any_element()
    }

    /// The card of what a turn changed, when it changed something.
    pub(super) fn turn_changes(chat: &Chat, end: usize, cx: &Context<Self>) -> AnyElement {
        let began = turn_start(&chat.messages, end);
        let files = changes(&chat.messages[began.unwrap_or_default()..end]);
        // A turn that began before what is loaded would read as the whole of it.
        let partial = began.is_none() && chat.more || files.iter().any(|file| file.cut);
        let theme = cx.theme();
        let counts = |added: usize, removed: usize| {
            div()
                .flex()
                .gap_2()
                .child(div().text_color(theme.success).child(format!("+{added}")))
                .child(div().text_color(theme.danger).child(format!("−{removed}")))
        };
        let single = files.len() == 1 && !partial;
        let all_key = format!("turn-all-{end}");
        let shown = if chat.opened.contains(&all_key) {
            files.len()
        } else {
            files.len().min(SHOWN_FILES)
        };
        let head = (!single).then(|| {
            let added = files.iter().map(|file| file.added).sum();
            let removed = files.iter().map(|file| file.removed).sum();
            let title = if files.len() == 1 {
                tr("1 changed file").to_owned()
            } else {
                trf("{} changed files", &[&files.len().to_string()])
            };
            div()
                .flex()
                .gap_2()
                .px_2()
                .py_0p5()
                .child(title)
                .child(counts(added, removed))
                .children(partial.then(|| div().opacity(0.6).child(tr("Partial diff"))))
        });
        let directory = chat.composer.directory();
        let rows = files.iter().take(shown).enumerate().map(|(at, file)| {
            let key = format!("turn-{end}-{}", file.path);
            let open = chat.opened.contains(&key);
            let path = directory
                .and_then(|directory| std::path::Path::new(file.path).strip_prefix(directory).ok())
                .map_or_else(|| file.path.to_owned(), |path| path.display().to_string());
            let row = div()
                .id(ElementId::Name(format!("changed-{end}-{at}").into()))
                .debug_selector(move || format!("changed-{end}-{at}"))
                .flex()
                .gap_2()
                .px_2()
                .cursor_pointer()
                .child(if open { "▾" } else { "▸" })
                .child(div().min_w_0().truncate().child(path))
                .children(
                    file.deleted
                        .then(|| div().opacity(0.6).child(tr("Deleted"))),
                )
                .child(counts(file.added, file.removed))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
            let diffs = open.then(|| {
                let edits = file.edits.iter().enumerate();
                let cards = edits
                    .map(|(n, edit)| tools::change_card(&format!("turn-{end}-{at}-{n}"), edit, cx));
                div()
                    .debug_selector(|| "turn-diff".to_owned())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .pb_1()
                    .children(cards)
            });
            div().flex().flex_col().child(row).children(diffs)
        });
        let more = (files.len() > shown).then(|| {
            let hidden = (files.len() - shown).to_string();
            div()
                .id(ElementId::Name(all_key.clone().into()))
                .px_2()
                .cursor_pointer()
                .opacity(0.6)
                .child(trf("Show {} more", &[&hidden]))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&all_key, cx)))
        });
        div()
            .debug_selector(move || format!("turn-changes-{end}"))
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .children(head)
            .children(rows)
            .children(more)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Message, ToolCall};
    use serde_json::json;

    use super::{Row, changes, row_of, rows, run_from, sentence, turn_ends};

    fn call(name: &str, input: &serde_json::Value, failed: bool) -> Message {
        let mut call = ToolCall::new(name, name, input);
        call.answered("", failed);
        Message {
            from_user: false,
            text: name.to_owned(),
            tool: true,
            call: Some(Box::new(call)),
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        }
    }

    #[test]
    fn a_run_reads_as_one_sentence_in_the_order_of_the_work() {
        let calls = [
            call("Read", &json!({}), false),
            call("Edit", &json!({}), false),
            call("Read", &json!({}), false),
            call("Bash", &json!({}), false),
        ];
        assert_eq!(
            sentence(&calls, false),
            "Read 2 files, edited 1 file, and ran 1 command"
        );
        assert_eq!(
            sentence(&calls[..2], true),
            "Reading 1 file and editing 1 file"
        );
        assert_eq!(run_from(&calls, 0), Some(4));
        assert_eq!(run_from(&calls, 3), None);
    }

    #[test]
    fn a_run_counts_what_failed_apart_from_what_a_stop_cut_short() {
        let none = serde_json::json!({});
        let mut messages = vec![
            call("Bash", &none, true),
            call("Bash", &none, false),
            call("Bash", &none, false),
        ];
        messages[2].call.as_mut().expect("a call").output = None;
        // Without a stop, a call that has not answered counts as neither.
        assert_eq!(super::outcome(&messages, 0, 3), (1, 0));
        let mut stop = call("Bash", &none, false);
        (stop.call, stop.tool, stop.aside) = (None, false, Some(orcxide_core::Aside::Interrupted));
        messages.push(stop);
        assert_eq!(super::outcome(&messages, 0, 3), (1, 1));
        assert_eq!(
            super::counted((1, 1)).as_deref(),
            Some("· 1 failed, 1 interrupted")
        );
        assert_eq!(super::counted((0, 0)), None);
    }

    #[test]
    fn a_command_of_the_browser_is_told_apart() {
        for (command, browses) in [
            ("orcxide goto https://example.com --json", true),
            (
                "cd web && ORCXIDE_X=1 /usr/bin/orcxide tab create --url a",
                true,
            ),
            ("orcxide browser snapshot", true),
            ("orcxide terminal list", false),
            ("echo 'orcxide goto a'", false),
            ("orcxide tab move", false),
        ] {
            let call = call("Bash", &serde_json::json!({ "command": command }), false);
            let call = call.call.as_deref().expect("a call");
            assert_eq!(super::browses(call), browses, "{command}");
        }
    }

    #[test]
    fn the_page_shown_is_that_of_the_newest_call_that_names_one() {
        let run = |command: &str| call("Bash", &serde_json::json!({ "command": command }), false);
        let messages = [
            run("orcxide browser snapshot --page a1"),
            run("orcxide browser click --element @e1 --page=b2 --json"),
            run("orcxide browser snapshot"),
            run("echo --page c3"),
        ];
        let calls = messages.iter().filter_map(|m| m.call.as_deref());
        assert_eq!(super::named_page(calls).as_deref(), Some("b2"));
        let calls = messages[2..].iter().filter_map(|m| m.call.as_deref());
        assert_eq!(super::named_page(calls), None);
    }

    #[test]
    fn a_turn_sums_what_its_calls_changed() {
        let edit = |path: &str, failed| {
            let input = json!({"file_path": path, "old_string": "a", "new_string": "b"});
            call("Edit", &input, failed)
        };
        let turn = [edit("/w/a", false), edit("/w/a", false), edit("/w/b", true)];
        let files = changes(&turn);
        assert_eq!(files.len(), 1);
        assert_eq!(
            (files[0].added, files[0].removed, files[0].edits.len()),
            (2, 2, 2)
        );
        assert!(turn_ends(&turn, 2, false) && !turn_ends(&turn, 2, true));
        assert!(!turn_ends(&turn, 0, false));
        let all = super::Folds::default();
        assert_eq!(rows(&turn, false, &all), [Row::Run(0, 3), Row::Changes(3)]);
        assert_eq!(rows(&turn, true, &all), [Row::Run(0, 3)]);
        assert_eq!(row_of(&turn, false, &all, 2), 0);
        let folded = super::Folds {
            hidden: [0, 1, 2].into(),
            ..super::Folds::default()
        };
        assert_eq!(rows(&turn, false, &folded), [Row::Changes(3)]);
    }
}
