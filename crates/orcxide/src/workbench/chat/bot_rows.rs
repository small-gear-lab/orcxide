// What a bot's chat does with what orcxide typed to it and with a reply of the quiet marker follows Orca
// (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/shared/native-chat/transcript/bot-chat/native-chat-bot-chat-rows.ts
//   src/shared/native-chat/transcript/bot-chat/native-chat-bot-update-line.ts
//   src/shared/native-chat/transcript/turns/native-chat-quiet-turns.ts
//   src/shared/native-chat/transcript/turns/native-chat-acting-turns.ts
//   src/shared/bot-quiet-result.ts
//   src/renderer/src/components/native-chat/NativeChatBotCreatedRow.tsx
//   src/renderer/src/components/native-chat/messages/rows/NativeChatBotUpdateFold.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A bot's chat does not show what orcxide typed to the bot as the words of its owner: the first prompt is when the
//! chat started, a handed workspace is a line, and everything else is an update; updates in a row are one row. A turn
//! that nobody asked for and that ended in `NO_REPLY` is not shown.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{Aside, BOT_QUIET_MARKER, Bot, Message, is_quiet_bot_reply};

use super::mail::Card;
use super::turns::Folds;
use super::{Chat, opened, rows, runs};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::bot_home::one_line;

/// What a chat knows of the bot it is of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct BotChat {
    pub(super) name: String,
    /// The names and prompts of the automations that run in the home of the bot.
    pub(super) prompts: Vec<(String, String)>,
}

/// What orcxide typed to a bot of its own accord.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Told {
    /// The first prompt of a bot that was just made.
    Kickoff,
    /// A workspace was handed to the bot, with what the owner asked for.
    TookOver {
        workspace: String,
        goal: String,
    },
    Update(Card),
}

const KICKOFF: &str = "orcxide: you were just created";
const TOOK_OVER: &str = "[orcxide: your owner just handed you the workspace ";
const GOAL: &str = "Your owner's words:";
const NOTE: &str = " [orcxide: ";

fn update(lead: impl Into<String>, preview: impl Into<String>, body: impl Into<String>) -> Told {
    Told::Update(Card {
        lead: lead.into(),
        preview: preview.into(),
        body: body.into(),
        from: None,
    })
}

/// `text` without the notes of orcxide to the agent.
fn without_notes(text: &str) -> String {
    let mut rest = text;
    let mut said = String::new();
    while let Some((before, after)) = rest.split_once(NOTE) {
        said.push_str(before);
        rest = after.split_once(']').map_or("", |(_, after)| after);
    }
    said.push_str(rest);
    said.trim().to_owned()
}

/// What orcxide typed, if `text` is that.
pub(super) fn told(text: &str, bot: &BotChat) -> Option<Told> {
    let text = text.trim();
    if text.starts_with(KICKOFF) {
        return Some(Told::Kickoff);
    }
    if let Some(rest) = text.strip_prefix(TOOK_OVER) {
        let (workspace, rest) = rest.split_once(" (path:")?;
        let goal = rest.split_once(GOAL).map_or("", |(_, goal)| goal.trim());
        return Some(Told::TookOver {
            workspace: workspace.to_owned(),
            goal: goal.to_owned(),
        });
    }
    // What happened to an item of the bot.
    if let Some(rest) = text.strip_prefix("Item #")
        && text.contains(NOTE)
    {
        let number: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if !number.is_empty() {
            let said = without_notes(text);
            let preview = said
                .split_once('"')
                .map_or_else(|| said.clone(), |(_, rest)| rest.replacen('"', "", 1));
            return Some(update(format!("#{number}"), preview, said));
        }
    }
    if let Some((before, why)) = text.split_once("[orcxide: This is your wait \"") {
        let name = why.split_once("\": ").map_or("", |(name, _)| name);
        return Some(update(name, tr("Wait over"), before.trim()));
    }
    if let Some((before, _)) = text.split_once("[orcxide: this retries run ") {
        let before = before.trim();
        let name = automation_of(before, bot).unwrap_or_else(|| tr("Automation"));
        return Some(update(name, tr("Ran"), before));
    }
    if let Some(rest) = text.strip_prefix("[orcxide: @") {
        let (author, rest) = rest.split_once(' ')?;
        let preview = rest
            .split_once(", on ")
            .and_then(|(_, of)| of.split_once(": "))
            .map_or(rest, |(of, _)| of);
        return Some(update(format!("@{author}"), preview, text));
    }
    if let Some((name, said)) = text
        .strip_prefix("Result of \"")
        .and_then(|rest| rest.split_once("\":"))
    {
        let said = said.trim();
        return Some(update(name, said, said));
    }
    if let Some((name, rest)) = text
        .strip_prefix("Automation \"")
        .and_then(|rest| rest.split_once("\" (run "))
        && (rest.contains(") is waiting on a ") || rest.contains(") has had no output for "))
    {
        let said = rest.split_once(") ").map_or(rest, |(_, said)| said);
        return Some(update(name, said, text));
    }
    if text.starts_with("Your previous Home Chat (") || text.starts_with("Side chat ") {
        let preview = text.split_once(". ").map_or(text, |(first, _)| first);
        if text.contains("Runs were handed over") || text.contains("handed its custody") {
            return Some(update("orcxide", preview, text));
        }
    }
    automation_of(text, bot).map(|name| update(name, tr("Ran"), text))
}

/// The automation of the bot whose prompt `text` is.
fn automation_of<'a>(text: &str, bot: &'a BotChat) -> Option<&'a str> {
    bot.prompts
        .iter()
        .find(|(_, prompt)| !prompt.is_empty() && one_line(prompt) == text)
        .map(|(name, _)| name.as_str())
}

/// The turn that begins with `text` was not opened by a person typing: nobody waits for its answer.
fn without_asking(text: &str, bot: Option<&BotChat>) -> bool {
    let text = text.trim();
    crate::cli::noticed(text).is_some()
        || crate::cli::typed_task(text).is_some()
        || crate::cli::typed_message(text).is_some()
        || crate::google::setup::cards::told_by_a_card(text)
        || bot.is_some_and(|bot| told(text, bot).is_some())
}

/// What an agent said: neither a call nor an event.
const fn words(message: &Message) -> bool {
    message.said() && !message.from_user && !message.text.is_empty()
}

/// Whether `text` is nothing but the marker; outside a bot's chat only the bare one counts.
fn is_marker(text: &str, bot: bool) -> bool {
    if bot {
        is_quiet_bot_reply(text)
    } else {
        text.trim() == BOT_QUIET_MARKER
    }
}

/// Whether words that still arrive may yet end as the marker.
fn may_become_marker(text: &str, bot: bool) -> bool {
    let text = text.trim();
    let bare = if bot {
        text.trim_start_matches(['`', '*', '_'])
    } else {
        text
    };
    is_marker(text, bot) || BOT_QUIET_MARKER.starts_with(bare)
}

/// `text` without the lines of the marker before and after its words, which a bot's reply may carry.
pub(super) fn without_marker(text: &str) -> &str {
    if !text.contains(BOT_QUIET_MARKER) {
        return text;
    }
    let mut kept = text.trim();
    while let Some((first, rest)) = kept.split_once('\n')
        && is_quiet_bot_reply(first)
    {
        kept = rest.trim_start();
    }
    while let Some((rest, last)) = kept.rsplit_once('\n')
        && is_quiet_bot_reply(last)
        // A marker inside a block of code is code.
        && rest.matches("```").count() % 2 == 0
    {
        kept = rest.trim_end();
    }
    kept
}

/// Calls that only put away what ran in the background: a report before them is still the answer.
fn teardown(message: &Message) -> bool {
    message.call.as_deref().is_some_and(|call| {
        ["TaskStop", "KillShell", "task_stop", "kill_shell"].contains(&call.name.as_str())
    })
}

/// A call that did something others see: an item, a post, a worker or an automation.
fn acts(message: &Message) -> bool {
    let Some(call) = message.call.as_deref().filter(|call| !call.failed) else {
        return false;
    };
    let command = call.command.as_deref().unwrap_or_default();
    let ours = command.contains("ORCXIDE_CLI") || command.contains("orcxide ");
    let did = [
        "bot item add",
        "bot item set",
        "bot post",
        "bot reply",
        "bot github reply",
        "slack post",
        "slack attach",
        "linear comment",
        "linear create",
        "linear save-issue",
        "gmail send",
        "orchestration send",
        "worker-start",
        "automations create",
        "automations edit",
    ];
    ours && did.iter().any(|did| command.contains(did))
        || [
            "pr comment",
            "pr review",
            "pr create",
            "issue comment",
            "issue create",
        ]
        .iter()
        .any(|did| command.contains(&format!("gh {did}")))
}

/// Cards that outlive a turn that is not shown.
fn stays(message: &Message) -> bool {
    let call = message.call.as_deref();
    let given =
        call.is_some_and(|call| call.subagent.is_some() || super::started::given(call).is_some());
    given
        || matches!(
            message.aside,
            Some(Aside::Compaction | Aside::ContextCleared)
        )
}

/// Take out of `folds` what a quiet reply leaves of each turn, and note the updates that fold together.
pub(super) fn quiet(folds: &mut Folds, messages: &[Message], working: bool, bot: Option<&BotChat>) {
    let in_bot = bot.is_some();
    if let Some(bot) = bot {
        for (at, message) in messages.iter().enumerate() {
            let text = message.text.trim();
            let mail = crate::cli::noticed(text).is_some()
                || crate::cli::typed_task(text).is_some()
                || crate::cli::typed_message(text).is_some();
            if message.from_user && (mail || matches!(told(text, bot), Some(Told::Update(_)))) {
                folds.updates.insert(at);
            }
        }
    }
    let mut start = messages.iter().position(|m| m.from_user);
    while let Some(asker) = start {
        let next = messages[asker + 1..].iter().position(|m| m.from_user);
        let end = next.map_or(messages.len(), |next| asker + 1 + next);
        start = next.map(|_| end);
        let turn = &messages[asker + 1..end];
        let last_words = turn.iter().rposition(words);
        if working && next.is_none() {
            // The reply that is being written is held back while it may be the marker.
            if let Some(at) = last_words
                && at + 1 == turn.len()
                && may_become_marker(&turn[at].text, in_bot)
            {
                folds.hidden.insert(asker + 1 + at);
            }
            continue;
        }
        let marker = |m: &Message| words(m) && is_marker(&m.text, in_bot);
        let prose = turn.iter().any(|m| words(m) && !marker(m));
        let ends = last_words.is_some_and(|at| marker(&turn[at]));
        // A report that no other work followed is the answer, and the marker after it says nothing.
        let report = last_words.filter(|_| ends).is_some_and(|at| {
            turn[..at]
                .iter()
                .rev()
                .find(|m| (words(m) && !marker(m)) || (m.tool && !teardown(m)))
                .is_some_and(|m| !m.tool)
        });
        let used_tools = turn.iter().any(|m| m.tool);
        let shows = turn.iter().any(|m| {
            m.aside == Some(Aside::Error)
                || m.call.as_deref().is_some_and(|call| {
                    call.failed || call.subagent.is_some() || call.name == "AskUserQuestion"
                })
        });
        let kept = turn.iter().any(|m| {
            matches!(m.aside, Some(Aside::Error | Aside::Interrupted)) || !m.pictures.is_empty()
        }) || !runs::changes(turn).is_empty()
            || !opened::opened(turn).is_empty();
        let silent = (ends && !report) || (in_bot && used_tools && !prose && !shows);
        if silent && !kept && without_asking(&messages[asker].text, bot) {
            folds.no_bar.insert(asker);
            folds.turns.remove(&asker);
            for (at, message) in turn.iter().enumerate() {
                if stays(message) {
                    folds.hidden.remove(&(asker + 1 + at));
                } else {
                    folds.hidden.insert(asker + 1 + at);
                }
            }
            continue;
        }
        let automation = bot.is_some_and(|bot| {
            matches!(told(&messages[asker].text, bot), Some(Told::Update(card)) if card.preview == tr("Ran"))
        });
        let nothing = !prose && !automation && !turn.iter().any(acts);
        for (at, message) in turn.iter().enumerate() {
            if !marker(message) {
                continue;
            }
            if nothing && Some(at) == last_words {
                folds.nothing.insert(asker + 1 + at);
            } else {
                folds.hidden.insert(asker + 1 + at);
            }
        }
    }
}

/// A line across the conversation, with when it was.
fn divider(index: usize, label: Option<String>, at: Option<i64>, cx: &App) -> AnyElement {
    let time = at.and_then(|at| rows::time(index, at));
    let line = div()
        .debug_selector(move || format!("bot-line-{index}"))
        .flex()
        .justify_center()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground);
    let both = label.is_some() && time.is_some();
    line.children(label)
        .children(both.then_some("·"))
        .children(time)
        .into_any_element()
}

/// The reply that is nothing but the marker in a turn that did nothing else.
pub(super) fn nothing_to_report(index: usize, cx: &App) -> AnyElement {
    div()
        .debug_selector(move || format!("nothing-to-report-{index}"))
        .text_color(cx.theme().muted_foreground)
        .child(tr("Nothing to report"))
        .into_any_element()
}

/// What stands in the place of a message that orcxide typed. `None` for the words of a person; the words of the
/// owner that came with a handed workspace are given back to be shown as theirs.
pub(super) enum Drawn<'a> {
    Whole(AnyElement),
    Above(AnyElement, &'a str),
}

impl Workbench {
    /// What was said, as the chat of a bot shows it: what orcxide typed is told in a line, and the agent's
    /// no-reply marker is left out. `said` draws the words that stay.
    pub(super) fn said_of_bot<'a>(
        chat: &Chat,
        index: usize,
        message: &'a Message,
        (words, bots): (&'a str, &[Bot]),
        cx: &Context<Self>,
        said: impl FnOnce(&'a str) -> AnyElement,
    ) -> AnyElement {
        match Self::told_row(chat, index, message, bots, cx) {
            Some(Drawn::Whole(row)) => row,
            // A line, with the words of the owner that came with it below.
            Some(Drawn::Above(line, typed)) => {
                let words = if typed.is_empty() { words } else { typed };
                div().child(line).child(said(words)).into_any_element()
            }
            None if chat.bot.is_some() && !message.from_user => said(without_marker(words)),
            None => said(words),
        }
    }

    fn told_row<'a>(
        chat: &Chat,
        index: usize,
        message: &'a Message,
        bots: &[Bot],
        cx: &Context<Self>,
    ) -> Option<Drawn<'a>> {
        let bot = chat.bot.as_ref().filter(|_| message.from_user)?;
        match told(&message.text, bot)? {
            Told::Kickoff => {
                let earlier = chat.messages[..index]
                    .iter()
                    .any(|m| m.from_user && m.text.trim().starts_with(KICKOFF));
                let label = earlier.then(|| trf("{} started setting up again", &[&bot.name]));
                Some(Drawn::Whole(divider(index, label, message.at, cx)))
            }
            Told::TookOver { workspace, goal } => {
                let label = trf("Took over {}", &[&workspace]);
                let line = divider(index, Some(label), message.at, cx);
                let typed = message.text.split_once(GOAL).map(|(_, goal)| goal.trim());
                Some(match typed.filter(|_| !goal.is_empty()) {
                    Some(goal) => Drawn::Above(line, goal),
                    None => Drawn::Whole(line),
                })
            }
            Told::Update(card) => Some(Drawn::Whole(Self::told_card(
                chat,
                index,
                message,
                (&card, bots),
                cx,
            ))),
        }
    }

    /// Updates in a row as one, which opens to all of them.
    pub(super) fn updates_row(
        chat: &Chat,
        members: &[usize],
        found: Option<usize>,
        one: &dyn Fn(usize) -> AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (Some(&first), Some(&newest)) = (members.first(), members.last()) else {
            return div().into_any_element();
        };
        let at = chat.messages[first].at;
        let key = format!(
            "updates-{}",
            at.map_or_else(|| first.to_string(), |at| at.to_string())
        );
        let open = chat.opened.contains(&key) || found.is_some_and(|at| members.contains(&at));
        let text = chat.messages[newest].text.trim();
        let line = chat
            .bot
            .as_ref()
            .and_then(|bot| match told(text, bot)? {
                Told::Update(card) => Some(card),
                _ => None,
            })
            .or_else(|| Self::mail_of(chat, &chat.messages[newest]))
            .map_or_default(|card| {
                let preview = card.preview.lines().next().unwrap_or_default();
                format!("{}: {preview}", card.lead)
            });
        let head = div()
            .id(("bot-updates", first))
            .debug_selector(move || format!("bot-updates-{first}"))
            .flex()
            .gap_2()
            .min_w_0()
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .child(if open { "▾" } else { "▸" })
            .child(
                div()
                    .flex_none()
                    .child(trf("{} updates", &[&members.len().to_string()])),
            )
            .child(div().flex_1().min_w_0().truncate().child(line))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
        let shown = open.then(|| {
            div()
                .pl_4()
                .flex()
                .flex_col()
                .gap_1()
                .children(members.iter().map(|&at| one(at)))
        });
        div()
            .flex()
            .flex_col()
            .child(head)
            .children(shown)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Message, ToolCall};

    use super::{BotChat, Folds, Told, quiet, told, without_marker};

    fn said(from_user: bool, text: &str) -> Message {
        Message {
            from_user,
            text: text.to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: Some(5),
            aside: None,
            record: None,
        }
    }

    fn ran(command: &str) -> Message {
        let input = serde_json::json!({"command": command});
        Message {
            tool: true,
            call: Some(Box::new(ToolCall::new("1", "Bash", &input))),
            ..said(false, "")
        }
    }

    fn bot() -> BotChat {
        BotChat {
            name: "Scout".to_owned(),
            prompts: vec![("nightly".to_owned(), "Read the\nlogs".to_owned())],
        }
    }

    fn lead(text: &str) -> (String, String) {
        match told(text, &bot()) {
            Some(Told::Update(card)) => (card.lead, card.preview),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn what_orcxide_typed_is_told_apart_from_the_words_of_the_owner() {
        let kickoff = crate::workbench::bot_home::one_line(&orcxide_core::bot_kickoff());
        assert_eq!(told(&kickoff, &bot()), Some(Told::Kickoff));
        let item =
            "Item #2 \"Tag it\": Merge? → Wait [orcxide: Your owner answered your question.]";
        assert_eq!(
            lead(item),
            ("#2".to_owned(), "Tag it: Merge? → Wait".to_owned())
        );
        let wait = "Look again [orcxide: This is your wait \"ci\": the time it was set for came. The wait is over.]";
        assert_eq!(lead(wait), ("ci".to_owned(), "Wait over".to_owned()));
        assert_eq!(
            lead("Read the logs"),
            ("nightly".to_owned(), "Ran".to_owned())
        );
        assert_eq!(
            lead("Result of \"nightly\": Two wait."),
            ("nightly".to_owned(), "Two wait.".to_owned())
        );
        let handed = "[orcxide: your owner just handed you the workspace relay (path:/w/relay). It is yours.] Ask. \
                      Your owner's words: ship it";
        assert_eq!(
            told(handed, &bot()),
            Some(Told::TookOver {
                workspace: "relay".to_owned(),
                goal: "ship it".to_owned(),
            })
        );
        assert_eq!(told("Read the logs please", &bot()), None);
        assert_eq!(without_marker("NO_REPLY\nDone.\nNO_REPLY"), "Done.");
    }

    fn folded(messages: &[Message], working: bool) -> Folds {
        let mut folds = Folds::default();
        quiet(&mut folds, messages, working, Some(&bot()));
        folds
    }

    #[test]
    fn a_quiet_turn_that_nobody_asked_for_is_not_shown() {
        let messages = [
            said(true, "Read the logs"), // 0
            said(false, "Looking."),     // 1
            ran("ls"),                   // 2
            said(false, "NO_REPLY"),     // 3
            said(true, "Read the logs"), // 4
            ran("ls"),                   // 5
        ];
        let folds = folded(&messages, false);
        assert_eq!(folds.hidden, [1, 2, 3, 5].into());
        assert_eq!(folds.no_bar, [0, 4].into());
        assert_eq!(folds.updates, [0, 4].into());
    }

    #[test]
    fn a_report_before_the_marker_and_the_answer_to_a_person_stay() {
        let messages = [
            said(true, "Read the logs"), // 0
            said(false, "Two errors."),  // 1
            said(false, "NO_REPLY"),     // 2
            said(true, "anything new?"), // 3
            said(false, "**NO_REPLY**"), // 4
            said(true, "and now?"),      // 5
            said(false, "NO_RE"),        // 6
        ];
        let folds = folded(&messages, true);
        assert_eq!(folds.hidden, [2, 6].into());
        assert_eq!(folds.nothing, [4].into());
        assert!(folds.no_bar.is_empty());
    }

    #[test]
    fn a_turn_that_acted_does_not_say_there_is_nothing_to_report() {
        let messages = [
            said(true, "close it"),
            ran("\"$ORCXIDE_CLI\" bot item set 2 --status done"),
            said(false, "NO_REPLY"),
        ];
        let folds = folded(&messages, false);
        assert_eq!(folds.hidden, [2].into());
        assert!(folds.nothing.is_empty());
    }
}
