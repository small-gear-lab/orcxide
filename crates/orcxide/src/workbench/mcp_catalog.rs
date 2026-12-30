// The servers that "Add a server" lists are those of Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/mcp-servers/mcp-server-catalog.ts
//   src/shared/bots/connectors/bot-mcp-apps.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The catalog of MCP servers that are added by a press. They are reached at their address; the agents sign in to
//! those that ask for it.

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
}

pub(super) struct App {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) line: &'static str,
    pub(super) url: &'static str,
    pub(super) category: Category,
    /// The address is a usual one, which is to be looked at before it is added.
    pub(super) fills: bool,
}

pub(super) const APPS: &[App] = &[
    App {
        id: "vercel",
        name: "Vercel",
        line: "Check deployments and read their logs",
        url: "https://mcp.vercel.com",
        category: Category::Coding,
        fills: false,
    },
    App {
        id: "sentry",
        name: "Sentry",
        line: "Look into errors and the events behind them",
        url: "https://mcp.sentry.dev/mcp",
        category: Category::Monitoring,
        fills: false,
    },
    App {
        id: "datadog",
        name: "Datadog",
        line: "Search logs, metrics and monitors",
        url: "https://mcp.datadoghq.com/v1/mcp",
        category: Category::Monitoring,
        fills: true,
    },
    App {
        id: "posthog",
        name: "PostHog",
        line: "Query product analytics and feature flags",
        url: "https://mcp.posthog.com/mcp",
        category: Category::Monitoring,
        fills: false,
    },
    App {
        id: "cloudflare",
        name: "Cloudflare",
        line: "Manage Workers, DNS and the rest of an account",
        url: "https://mcp.cloudflare.com/mcp",
        category: Category::Coding,
        fills: false,
    },
    App {
        id: "supabase",
        name: "Supabase",
        line: "Query databases and manage projects",
        url: "https://mcp.supabase.com/mcp",
        category: Category::Coding,
        fills: false,
    },
    App {
        id: "neon",
        name: "Neon",
        line: "Run SQL and manage Postgres branches",
        url: "https://mcp.neon.tech/mcp",
        category: Category::Coding,
        fills: false,
    },
    App {
        id: "netlify",
        name: "Netlify",
        line: "Deploy sites and check their builds",
        url: "https://mcp.netlify.com/mcp",
        category: Category::Coding,
        fills: false,
    },
    App {
        id: "gitlab",
        name: "GitLab",
        line: "Read and update issues and merge requests",
        url: "https://gitlab.com/api/v4/mcp",
        category: Category::Coding,
        fills: true,
    },
    App {
        id: "context7",
        name: "Context7",
        line: "Current docs and examples for code libraries",
        url: "https://mcp.context7.com/mcp",
        category: Category::Coding,
        fills: false,
    },
    App {
        id: "linear",
        name: "Linear",
        line: "Read and update issues and projects",
        url: "https://mcp.linear.app/mcp",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "atlassian",
        name: "Atlassian",
        line: "Jira issues and Confluence pages",
        url: "https://mcp.atlassian.com/v2/mcp",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "notion",
        name: "Notion",
        line: "Search, read and edit pages",
        url: "https://mcp.notion.com/mcp",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "stripe",
        name: "Stripe",
        line: "Look up payments, customers and subscriptions",
        url: "https://mcp.stripe.com",
        category: Category::More,
        fills: false,
    },
    App {
        id: "clickup",
        name: "ClickUp",
        line: "Manage tasks, lists and docs",
        url: "https://mcp.clickup.com/mcp",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "airtable",
        name: "Airtable",
        line: "Query and edit bases, tables and records",
        url: "https://mcp.airtable.com/mcp",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "todoist",
        name: "Todoist",
        line: "Add, sort and complete tasks",
        url: "https://ai.todoist.net/mcp",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "zapier",
        name: "Zapier",
        line: "Run actions in the apps you set up in Zapier",
        url: "https://mcp.zapier.com/api/v1/connect",
        category: Category::Docs,
        fills: false,
    },
    App {
        id: "granola",
        name: "Granola",
        line: "Search meeting notes and transcripts",
        url: "https://mcp.granola.ai/mcp",
        category: Category::More,
        fills: false,
    },
    App {
        id: "intercom",
        name: "Intercom",
        line: "Search conversations, contacts and articles",
        url: "https://mcp.intercom.com/mcp",
        category: Category::More,
        fills: true,
    },
];
