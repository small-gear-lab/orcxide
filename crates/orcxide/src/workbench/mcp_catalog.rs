// The servers that "Add a server" lists are those of Orca (https://github.com/stablyai/orca), commit a89d54042:
//   src/shared/mcp-servers/mcp-server-catalog.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The catalog of MCP servers that are added by a press: GitHub and Linear, and the apps that bots are offered
//! ([`crate::bot_apps`]), with their sites and hosts.

use crate::bot_apps::{APPS, App, Variable};

/// The groups the list is narrowed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Category {
    Coding,
    Chat,
    Monitoring,
    Docs,
    More,
}

impl Category {
    pub(super) const ALL: [Self; 5] = [
        Self::Coding,
        Self::Chat,
        Self::Monitoring,
        Self::Docs,
        Self::More,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Coding => "Coding",
            Self::Chat => "Chat",
            Self::Monitoring => "Monitoring",
            Self::Docs => "Docs and projects",
            Self::More => "More",
        }
    }

    pub(super) fn of(app: &App) -> Self {
        match app.category {
            "coding" => Self::Coding,
            "chat" => Self::Chat,
            "monitoring" => Self::Monitoring,
            "docs" => Self::Docs,
            _ => Self::More,
        }
    }
}

/// GitHub wants a token in a header, which is typed before it is added.
pub(super) static GITHUB: App = App {
    id: "github",
    name: "GitHub",
    line: "Issues, pull requests and code search",
    url: "https://api.githubcopilot.com/mcp/",
    variable: Variable::None,
    sign_in: false,
    category: "coding",
};

static LINEAR: App = App {
    id: "linear",
    name: "Linear",
    line: "Read and update issues and projects",
    url: "https://mcp.linear.app/mcp",
    variable: Variable::None,
    sign_in: true,
    category: "docs",
};

/// The list, in Orca's order.
pub(super) fn listed() -> impl Iterator<Item = &'static App> {
    let docs = APPS.iter().position(|app| app.category == "docs");
    let (before, after) = APPS.split_at(docs.unwrap_or(APPS.len()));
    std::iter::once(&GITHUB)
        .chain(before)
        .chain(std::iter::once(&LINEAR))
        .chain(after)
}
