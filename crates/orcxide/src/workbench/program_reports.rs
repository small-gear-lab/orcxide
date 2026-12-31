// What a status report of an agent carries (OSC 9999) is ported from Orca (https://github.com/stablyai/orca),
// commit 219953a35e:
//   src/shared/agent-status/contracts/agent-status-types.ts
//   src/shared/program-status/agent-status-projector.ts
//   src/shared/program-status/records.ts
//   src/main/agent-hooks/server/program-status/hook-precedence.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the program in a terminal says of its status by escape sequences. The hooks of an agent come first: see
//! `status::hooks_hold`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_kit::{Context, Window};
use orcxide_terminal::ProgramState;
use serde_json::{Value, json};

use super::Workbench;
use crate::layout::Id;
use crate::status::{Status, hooks_hold};

/// As many parts as Orca keeps of one terminal.
const MOST_PARTS: usize = 256;

impl Workbench {
    /// A program said its state by OSC 7501.
    pub(super) fn program_said(
        &mut self,
        pane: Id,
        state: ProgramState,
        msg: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.status_file_of(pane) else {
            return;
        };
        let busy = busy(&file);
        let words: &[&str] = match state {
            ProgramState::Working => &["working"],
            ProgramState::Blocked => &["waiting"],
            ProgramState::Done => &["done"],
            ProgramState::Error => &["done", "failed"],
            // At its prompt: what it was doing has ended. Else what it showed stays.
            ProgramState::Idle if busy => &["done"],
            ProgramState::Clear if busy => &["running"],
            ProgramState::Idle | ProgramState::Clear => &[],
        };
        let Some(&word) = words.first() else {
            if state == ProgramState::Clear {
                forget_parts(&file);
                cx.notify();
            }
            return;
        };
        if hooks_hold(&file, word, SystemTime::now()) {
            return;
        }
        if state == ProgramState::Clear {
            forget_parts(&file);
        }
        // What it waits for, or what came of its turn, for the notification.
        if let Some(msg) = msg {
            let said = json!({ "message": msg, "last_assistant_message": msg });
            // Without it the notification only says less.
            let _ = crate::said::keep(&file, word, &said.to_string());
        }
        self.take_report(&file, words, window, cx);
    }

    /// The program that reported is gone: what it was doing is no more. A finished turn stays to be seen.
    pub(super) fn program_ended(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.status_file_of(pane) else {
            return;
        };
        if hooks_hold(&file, "running", SystemTime::now()) {
            return;
        }
        forget_parts(&file);
        cx.notify();
        if busy(&file) {
            self.take_report(&file, &["running"], window, cx);
        }
    }

    /// A program said how a part of itself does: one that works or waits is listed as a subagent.
    pub(super) fn program_part(
        &self,
        pane: Id,
        id: &str,
        state: ProgramState,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.status_file_of(pane) else {
            return;
        };
        if hooks_hold(&file, "working", SystemTime::now()) {
            return;
        }
        let running = crate::subagents::running(&file);
        let kept = if matches!(state, ProgramState::Working | ProgramState::Blocked) {
            let listed = running.iter().any(|one| one.id == id);
            if listed || running.len() >= MOST_PARTS {
                return;
            }
            crate::subagents::started(&file, id, label)
        } else {
            // With it what it names below it ends.
            let below = format!("{id}/");
            running
                .iter()
                .filter(|one| one.id == id || one.id.starts_with(&below))
                .try_for_each(|one| crate::subagents::ended(&file, &one.id))
        };
        match kept {
            Ok(()) => cx.notify(),
            Err(error) => eprintln!("orcxide: {error}"),
        }
    }

    /// An agent reported its status by OSC 9999: `json` is the state, and maybe what it was asked and said.
    pub(super) fn agent_reported(
        &mut self,
        pane: Id,
        json: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let report: Value = serde_json::from_str(json).unwrap_or_default();
        let text = |field: &str| report.get(field).and_then(Value::as_str);
        let state = match text("state") {
            Some("working") => "working",
            Some("blocked" | "waiting") => "waiting",
            Some("done") => "done",
            _ => return,
        };
        let Some(file) = self.status_file_of(pane) else {
            return;
        };
        if hooks_hold(&file, state, SystemTime::now()) {
            return;
        }
        let said = json!({
            "prompt": text("prompt"),
            "last_assistant_message": text("lastAssistantMessage"),
            "tool_name": text("toolName"),
            "tool_input": text("toolInput").map(|input| json!({ "command": input })),
        });
        // Before the status, which is what is watched. Without it the notification only says less.
        let _ = crate::said::keep(&file, state, &said.to_string());
        let cancelled = state == "done" && report.get("interrupted") == Some(&Value::Bool(true));
        let words: &[&str] = if cancelled {
            &["done", "cancelled"]
        } else {
            &[state]
        };
        self.take_report(&file, words, window, cx);
    }

    fn status_file_of(&self, pane: Id) -> Option<PathBuf> {
        self.panes.get(&pane)?.status_file.clone()
    }

    fn take_report(
        &mut self,
        file: &Path,
        words: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if words
            .first()
            .is_none_or(|word| hooks_hold(file, word, SystemTime::now()))
        {
            return;
        }
        let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
        if crate::status::report(file, &words).is_ok() {
            self.read_statuses(window, cx);
        }
    }
}

fn forget_parts(file: &Path) {
    if let Err(error) = crate::subagents::forget(file) {
        eprintln!("orcxide: {error}");
    }
}

fn busy(file: &Path) -> bool {
    matches!(Status::read(file), Some(Status::Working | Status::Waiting))
}
