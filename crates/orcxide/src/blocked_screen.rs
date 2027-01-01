// Ported from Orca (https://github.com/stablyai/orca), commit b776a4d281:
//   src/main/runtime/agent-state-rules/blocked-text-layer.ts and the text anchors of its claude.json, codex.json,
//   copilot.json and cursor.json
//   src/main/runtime/terminal/wait/startup-dialog-blocked-signals.ts
//   src/main/runtime/terminal/wait/terminal-wait-detection.ts
//   src/renderer/src/components/automations/runs/automation-run-blocked-agent-text.ts
//   src/main/runtime/orchestration/workers/turn-stops/awaiting-worker-start-report.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which dialog, that only a person answers, is at the foot of a terminal: why an agent that says nothing stopped.

use std::sync::LazyLock;

use regex::Regex;

use crate::i18n::{tr, trf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    Update,
    TrustWorkspace,
    Folder,
    ModelMigration,
    HooksReview,
    Approval,
    StartupMenu,
    Prompt,
}

impl Blocked {
    /// The id that Orca gives it.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Update => "agent-update-prompt",
            Self::TrustWorkspace => "agent-trust-workspace",
            Self::Folder => "agent-cwd-prompt",
            Self::ModelMigration => "codex-model-migration-prompt",
            Self::HooksReview => "agent-hooks-review-prompt",
            Self::Approval => "agent-approval-prompt",
            Self::StartupMenu => "agent-startup-menu-prompt",
            Self::Prompt => "agent-interactive-prompt",
        }
    }

    /// Whether Orca counts it as a wait on a permission rather than on a question.
    pub const fn permission(self) -> bool {
        matches!(
            self,
            Self::Approval | Self::TrustWorkspace | Self::HooksReview
        )
    }

    /// As a coordinator is told what is shown.
    pub const fn screen(self) -> &'static str {
        match self {
            Self::Update => "an update prompt",
            Self::TrustWorkspace => "a workspace trust prompt",
            Self::Folder => "a working-directory prompt",
            Self::ModelMigration => "a model-change notice",
            Self::HooksReview => "a hooks review prompt",
            Self::Prompt => "a prompt",
            Self::Approval => "an approval prompt",
            Self::StartupMenu => "a startup menu",
        }
    }

    /// What the person is told the agent waits for.
    pub fn said(self, agent: Option<&str>) -> String {
        match self {
            Self::TrustWorkspace => agent.map_or_else(
                || tr("The agent is waiting for you to trust this folder.").to_owned(),
                |agent| trf("{} is waiting for you to trust this folder.", &[agent]),
            ),
            Self::Update => tr("The agent is waiting for you to answer an update prompt.").to_owned(),
            Self::Folder => tr("The agent is asking which folder to work in.").to_owned(),
            Self::ModelMigration => tr("The agent is asking you to choose a model.").to_owned(),
            Self::HooksReview => tr(
                "The agent is waiting for someone to review new or changed hooks (\"Hooks need review\"). Open this run and trust them, or remove them. Scheduled runs keep going and succeed once nothing needs review.",
            )
            .to_owned(),
            Self::Approval => tr("The agent is waiting for you to approve an action.").to_owned(),
            Self::StartupMenu | Self::Prompt => {
                tr("The agent stopped at a prompt that needs your answer.").to_owned()
            }
        }
    }
}

/// A dialog, and where in the text it starts.
type Found = (usize, Blocked);

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("a pattern of this file")
}

macro_rules! patterns {
    ($($name:ident = $source:expr;)*) => {
        $(static $name: LazyLock<Regex> = LazyLock::new(|| pattern($source));)*
    };
}

patterns! {
    SENTINEL = r"update available|new\s*vibe\s*release|choose working directory to|codex just got an upgrade|available\s*·|esc\s*skip|enter\s*(?:confirm|continue)\s*·|enter/esc\s*(?:continue|confirm)|hooks need review|do you trust|trust this|trusted workspace|press enter to (?:confirm|continue|view|insert)|press t to trust|new\s*mcp\s*servers?\s*found|custom\s*api\s*key|bypass\s*permissions\s*mode|external\s*claude\.md|turn\s*on\s*code\s*mode|permission required|requires permission|allow once|allow always|syntax theme:|choose the text style that looks best|select login method:|implement this plan\?|1\. use allow all for this session|run this command\?";
    CODEX_UPDATE_ROW = r"available\s*·\s*\d+\.\d+|enter\s*continue\s*·\s*esc\s*skip";
    HOOKS_KEY_ROW = r"enter\s*confirm\s*·(\s*esc\s*back)?";
    MIGRATION_KEY_ROW = r"enter/esc\s*(?:continue|confirm)\s*·";
    VIBE_HEADING = r"new\s*vibe\s*release";
    VIBE_UPDATE_NOW = r"update\s*now";
    VIBE_KEY_ROW = r"←→\s*navigate";
    VIBE_COMPOSER = r"─\s*>";
    RESTRICTED_MENU = r"1\.\s?open\s?(?:restricted|existing\s?task)[\s›]*2\.";
    CLAUDE_MENU_HEADING = r"new\s*mcp\s*servers?\s*found|detected\s*a\s*custom\s*api\s*key|running\s*in\s*bypass\s*permissions\s*mode|allow\s*external\s*claude\.md\s*file\s*imports";
    CLAUDE_MENU_KEY_ROW = r"enter\s*to\s*confirm\s*·\s*esc\s*to\s*cancel|space\s*to\s*select\s*·\s*esc\s*to\s*reject\s*all";
    CODE_MODE_OPTION = r"yes,\s*turn\s*on\s*code\s*mode";
    CODE_MODE_KEY_ROW = r"enter\s*to\s*confirm\s*·\s*esc\s*to\s*start\s*without\s*it";
    THEME_KEYS = r"ctrl\+t\s*to\s*(?:disable|enable)";
    PLAN_STAY = r"no,\s*stay\s*in\s*plan\s*mode";
    PLAN_KEY_ROW = r"enter\s*select\s*·\s*esc\s*back\s*$";
    AUTOPILOT_FIRST = r"1\.\s+use allow all for this session";
    AUTOPILOT_NEXT = r"[23]\.\s+use manual approval for this session";
    CURSOR_KEY = r"\((?:shift\+tab|ctrl\+[a-z]|esc(?: or [a-z])*|tab|enter|return|space|[a-z]|[↵⇧↹⎋⏎]{1,3})\)\s*$";
    COPILOT_MODE = r"(?:interactive|autopilot|plan)\s*·\s*(?:manual approval|assisted permissions|allow all)";
    COPILOT_CHOICE = r"^❯\s+\d+\.";
    SPINNER = r"[⠁-⣿]";
    MUSE_COMPOSER = r"──\s*❯";
}

fn last(pattern: &Regex, text: &str) -> Option<usize> {
    pattern.find_iter(text).last().map(|found| found.start())
}

/// Where the last `count` lines that say something begin.
fn last_lines(text: &str, count: usize) -> usize {
    let mut seen = 0;
    let mut end = text.len();
    while end > 0 {
        let start = text[..end].rfind('\n').map_or(0, |at| at + 1);
        if !text[start..end].trim().is_empty() {
            seen += 1;
            if seen >= count {
                return start;
            }
        }
        if start == 0 {
            break;
        }
        end = start - 1;
    }
    0
}

/// A startup dialog of Codex, by its key row or by the wording before Codex 0.157.
fn codex_dialog(text: &str, heading: &str, keys: &str, row: Option<usize>) -> Option<usize> {
    let legacy = text.rfind(heading).filter(|&at| text[at..].contains(keys));
    row.max(legacy)
}

fn startup_dialogs(text: &str, found: &mut Vec<Found>) {
    let enter = "press enter to continue";
    let update = last(&CODEX_UPDATE_ROW, text);
    found.extend(
        codex_dialog(text, "update available", enter, update).map(|at| (at, Blocked::Update)),
    );
    // The update menu of Mistral Vibe, until its composer is drawn under it.
    if let Some(at) = last(&VIBE_HEADING, text) {
        let rest = &text[at..];
        let after = VIBE_UPDATE_NOW.find(rest).map(|m| &rest[m.start()..]);
        let keys =
            after.and_then(|options| VIBE_KEY_ROW.find(options).map(|m| &options[m.start()..]));
        if keys.is_some_and(|keys| !VIBE_COMPOSER.is_match(keys)) {
            found.push((at, Blocked::Update));
        }
    }
    if let Some(at) = text
        .rfind("choose working directory to")
        .filter(|&at| text[at..].contains(enter))
    {
        found.push((at, Blocked::Folder));
    }
    let migration = last(&MIGRATION_KEY_ROW, text);
    found.extend(
        codex_dialog(text, "codex just got an upgrade", enter, migration)
            .map(|at| (at, Blocked::ModelMigration)),
    );
    // `enter confirm · esc back` ends a picker in the middle of a session, not the review of hooks.
    let hooks = HOOKS_KEY_ROW
        .captures_iter(text)
        .filter(|c| c.get(1).is_none())
        .last()
        .and_then(|c| c.get(0))
        .map(|m| m.start());
    found.extend(
        codex_dialog(text, "hooks need review", "press enter to confirm", hooks)
            .map(|at| (at, Blocked::HooksReview)),
    );
    found.extend(last(&RESTRICTED_MENU, text).map(|at| (at, Blocked::TrustWorkspace)));
    if let Some(at) = last(&CLAUDE_MENU_HEADING, text)
        && CLAUDE_MENU_KEY_ROW.is_match(&text[at..])
    {
        found.push((at, Blocked::StartupMenu));
    }
    if let Some(at) = last(&CODE_MODE_OPTION, text)
        && CODE_MODE_KEY_ROW.is_match(&text[at..])
    {
        found.push((at, Blocked::StartupMenu));
    }
}

/// The dialogs of one agent each, which the rules of Orca name.
fn anchored(text: &str, found: &mut Vec<Found>) {
    let mut of = |needle: &str, shown: &dyn Fn(&str) -> bool, blocked| {
        if let Some(at) = text.rfind(needle)
            && shown(&text[at..])
        {
            found.push((at, blocked));
        }
    };
    of(
        "syntax theme:",
        &|rest| THEME_KEYS.is_match(rest),
        Blocked::Prompt,
    );
    of(
        "choose the text style that looks best",
        &|rest| rest.contains("dark mode"),
        Blocked::Prompt,
    );
    of(
        "select login method:",
        &|rest| {
            rest.contains("claude account with subscription")
                || rest.contains("anthropic console account")
        },
        Blocked::Prompt,
    );
    of(
        "implement this plan?",
        &|rest| PLAN_STAY.is_match(rest) && PLAN_KEY_ROW.is_match(rest),
        Blocked::Prompt,
    );
    let tail = last_lines(text, 12);
    if let Some(at) = text[tail..].rfind("1. use allow all for this session") {
        let rest = &text[tail + at..];
        if AUTOPILOT_FIRST.is_match(rest)
            && AUTOPILOT_NEXT.is_match(rest)
            && rest.contains("↑/↓ to navigate · enter to select · esc to cancel")
        {
            found.push((tail + at, Blocked::Prompt));
        }
    }
    // The menu of cursor-agent, which ends the screen with a choice and its key.
    let tail = last_lines(text, 8);
    let region = &text[tail..];
    if let Some(at) = region.rfind("run this command?") {
        let choice = |row: &str| {
            CURSOR_KEY.is_match(row)
                && [
                    "run (once)",
                    "to allowlist?",
                    "run everything",
                    "skip & tell the agent",
                ]
                .iter()
                .any(|words| row.contains(words))
        };
        let rows: Vec<&str> = region.trim_end().lines().collect();
        if rows.iter().filter(|row| choice(row)).count() >= 2
            && rows.last().is_some_and(|row| choice(row))
        {
            found.push((tail + at, Blocked::Approval));
        }
    }
}

/// Where the latest prompt that is live is, which ends what was shown before it.
fn live_prompt(text: &str) -> Option<usize> {
    let at = |needle: &str, shown: &dyn Fn(&str) -> bool| {
        text.rfind(needle).filter(|&at| shown(&text[at..]))
    };
    [
        at("openai codex", &|rest| {
            rest.contains("model:") && rest.contains("directory:")
        }),
        at("openai codex (v", &|_| true),
        at("❯", &|rest| {
            rest.contains("────────")
                && COPILOT_MODE.is_match(rest)
                && !COPILOT_CHOICE.is_match(rest)
        }),
        at("cursor agent", &|rest| {
            rest.contains('→') || SPINNER.is_match(rest)
        }),
        at("muse code", &|rest| {
            (rest.contains("voice") && rest.contains("input") && rest.contains('❯'))
                || MUSE_COMPOSER.is_match(rest)
        }),
    ]
    .into_iter()
    .flatten()
    .max()
}

/// The dialog that waits at the foot of `screen`.
pub fn of(screen: &str) -> Option<Blocked> {
    let whole = screen.to_lowercase();
    // An answered dialog stays above, so only the foot is read.
    let text = &whole[last_lines(&whole, 12)..];
    if !SENTINEL.is_match(text) {
        return None;
    }
    let mut found = Vec::new();
    startup_dialogs(text, &mut found);
    let trust = ["do you trust", "trust this", "trusted workspace"]
        .iter()
        .filter_map(|words| text.rfind(words))
        .max();
    if let Some(at) = trust
        && ["workspace", "folder", "directory", "repo"]
            .iter()
            .any(|word| text[at..].contains(word))
    {
        found.push((at, Blocked::TrustWorkspace));
    }
    let keys = [
        "press enter to confirm",
        "press enter to continue",
        "press enter to view",
        "press enter to insert",
        "press t to trust",
    ]
    .iter()
    .filter_map(|words| text.rfind(words))
    .max();
    if let Some(at) = keys {
        let from = text.floor_char_boundary(at.saturating_sub(600));
        let around = &text[from..text.ceil_char_boundary((at + 200).min(text.len()))];
        let dialog = ["codex", "permission", "sandbox", "trust", "hook"]
            .iter()
            .any(|word| around.contains(word));
        if dialog && !found.iter().any(|&(other, _)| other >= from && other <= at) {
            found.push((at, Blocked::Prompt));
        }
    }
    anchored(text, &mut found);
    let permission = text
        .rfind("permission required")
        .max(text.rfind("requires permission"));
    if let Some(at) = permission {
        let segment = &text[at..text.ceil_char_boundary((at + 1500).min(text.len()))];
        let choices = ["allow once", "allow always", "reject", "deny"];
        if choices.iter().filter(|c| segment.contains(*c)).count() >= 2 {
            found.push((at, Blocked::Prompt));
        }
    }
    let (at, blocked) = found.into_iter().max_by_key(|&(at, _)| at)?;
    live_prompt(text)
        .is_none_or(|live| live <= at)
        .then_some(blocked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_at_the_foot_of_the_screen_is_named() {
        let trust = " Do you trust the files in this folder?\n ❯ 1. Yes, I trust this folder\n   2. No, exit\n\n Enter to confirm · Esc to cancel";
        assert_eq!(of(trust), Some(Blocked::TrustWorkspace));
        let update =
            "Update available! 0.1 -> 0.2\n 1. Update now\n 2. Skip\n Press enter to continue";
        assert_eq!(of(update), Some(Blocked::Update));
        let bypass = "WARNING: Claude Code running in Bypass Permissions mode\n ❯ 1. No, exit\n   2. Yes\n Enter to confirm · Esc to cancel";
        assert_eq!(of(bypass), Some(Blocked::StartupMenu));
        let cursor =
            "Run this command?\n ls\n → Run (once) (y)\n   Skip & tell the agent (esc or n)";
        assert_eq!(of(cursor), Some(Blocked::Approval));
        let open = "Permission required\n Allow once   Allow always   Reject";
        assert_eq!(of(open), Some(Blocked::Prompt));
    }

    #[test]
    fn what_was_answered_or_only_quoted_is_not() {
        assert_eq!(of("I will update the folder.\n> "), None);
        // A header of Codex drawn again under the dialog says it was answered.
        let after =
            "Do you trust this folder?\n 1. Yes\n OpenAI Codex (v0.150)\n model: x\n directory: /a";
        assert_eq!(of(after), None);
        let old = format!("Do you trust this folder?\n{}", "line\n".repeat(20));
        assert_eq!(of(&old), None);
        // A picker in the middle of a session is not the review of hooks.
        assert_eq!(of("choose a model\n enter confirm · esc back"), None);
    }
}
