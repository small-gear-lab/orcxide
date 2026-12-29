// How full the context of a structured chat is, as each agent reports it, follows Orca
// (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/main/claude/context-usage/claude-context-usage.ts
//   src/main/codex/structured/journal/codex-context-usage.ts
//   src/shared/native-chat/native-chat-context-usage-summary.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The report of the agent of a structured chat on its context: how much of the window is used, and with what.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One part of what fills the window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Category {
    /// The name the provider knows it by, when it sends one.
    pub id: Option<String>,
    pub name: String,
    pub tokens: u64,
    /// It is loaded when asked for, and is not counted.
    pub deferred: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub used: u64,
    pub window: u64,
    /// Empty where the provider does not break it down.
    pub categories: Vec<Category>,
}

/// The names that are printed for parts that come without an id.
const IDS: [(&str, &str); 11] = [
    ("System prompt", "system_prompt"),
    ("System tools", "system_tools"),
    ("MCP tools", "mcp_tools"),
    ("MCP instructions", "mcp_instructions"),
    ("Custom agents", "custom_agents"),
    ("Memory files", "memory_files"),
    ("Skills", "skills"),
    ("Messages", "messages"),
    ("Autocompact buffer", "autocompact_buffer"),
    ("Compact buffer", "compact_buffer"),
    ("Free space", "free_space"),
];

/// What the tokens of a part are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Used,
    /// Held back for compaction.
    Reserved,
    Free,
    /// Outside the window.
    Deferred,
}

impl Category {
    /// The id of the part, also where only its name came.
    pub fn known(&self) -> Option<&str> {
        self.id.as_deref().filter(|id| !id.is_empty()).or_else(|| {
            // Those that wait to be loaded say so after their name.
            let name = self.name.split(" (").next().unwrap_or_default();
            IDS.iter()
                .find(|(known, _)| *known == name)
                .map(|(_, id)| *id)
        })
    }

    pub fn group(&self) -> Group {
        match self.known() {
            _ if self.deferred => Group::Deferred,
            Some("free_space") => Group::Free,
            Some("autocompact_buffer" | "compact_buffer") => Group::Reserved,
            _ => Group::Used,
        }
    }
}

impl Report {
    /// Rounded, so that an over-limit conversation reads above 100.
    pub const fn percentage(&self) -> u64 {
        if self.window == 0 {
            return 0;
        }
        (self.used.saturating_mul(100) + self.window / 2) / self.window
    }

    /// The answer to `get_context_usage` of Claude Code.
    pub fn of_claude(response: &Value) -> Option<Self> {
        let number = |value: &Value, name: &str| value.get(name).and_then(Value::as_u64);
        let window = number(response, "rawMaxTokens")
            .filter(|&window| window > 0)
            .or_else(|| number(response, "maxTokens"))
            .filter(|&window| window > 0)?;
        let listed = response.get("categories").and_then(Value::as_array);
        let categories = listed
            .into_iter()
            .flatten()
            .filter_map(|part| {
                let text = |name| part.get(name).and_then(Value::as_str);
                Some(Category {
                    id: text("id").map(str::to_owned),
                    name: text("name")?.to_owned(),
                    tokens: number(part, "tokens").filter(|&tokens| tokens > 0)?,
                    deferred: part.get("isDeferred") == Some(&Value::Bool(true)),
                })
            })
            .take(64)
            .collect();
        Some(Self {
            used: number(response, "totalTokens")?,
            window,
            categories,
        })
    }

    /// The parameters of `thread/tokenUsage/updated` of Codex. Its last request measures the context; its total is
    /// what the thread has spent.
    pub fn of_codex(params: &Value) -> Option<Self> {
        let number = |pointer| params.pointer(pointer).and_then(Value::as_u64);
        Some(Self {
            used: number("/tokenUsage/last/totalTokens").filter(|&used| used > 0)?,
            window: number("/tokenUsage/modelContextWindow").filter(|&window| window > 0)?,
            categories: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_reports_of_both_agents_are_read() {
        let claude = Report::of_claude(&json!({
            "totalTokens": 50, "maxTokens": 100, "rawMaxTokens": 200,
            "categories": [
                {"name": "Messages", "tokens": 12},
                {"name": "MCP tools (deferred)", "tokens": 9, "isDeferred": true},
                {"name": "Free space", "tokens": 150},
                {"name": "Skills", "tokens": 0},
            ],
        }))
        .expect("read");
        assert_eq!((claude.window, claude.percentage()), (200, 25));
        let groups: Vec<Group> = claude.categories.iter().map(Category::group).collect();
        assert_eq!(groups, [Group::Used, Group::Deferred, Group::Free]);
        let codex = Report::of_codex(&json!({
            "tokenUsage": {"last": {"totalTokens": 3}, "modelContextWindow": 4},
        }))
        .expect("read");
        assert_eq!(codex.percentage(), 75);
        assert_eq!(Report::of_codex(&json!({})), None);
    }
}
