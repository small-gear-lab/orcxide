// Ported from `src/shared/bots/connectors/bot-mcp-apps.ts` of Orca (https://github.com/stablyai/orca), commit
// ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.

//! The vendors' own MCP servers that "Add apps" lists for a bot.

/// The order of the categories; one shows only while it lists an app.
pub const CATEGORIES: [(&str, &str); 7] = [
    ("coding", "Coding"),
    ("chat", "Chat"),
    ("monitoring", "Monitoring"),
    ("docs", "Docs and projects"),
    ("mail", "Mail and meetings"),
    ("sales", "Sales and support"),
    ("design", "Design"),
];

/// A blank in the URL of an app, which is filled when it is added.
#[derive(Debug)]
pub enum Variable {
    None,
    /// A site picked from a list, as its name, place and value; the first is the default.
    Sites {
        label: &'static str,
        sites: &'static [(&'static str, &'static str, &'static str)],
    },
    /// A host that can be typed.
    Host {
        label: &'static str,
        default: &'static str,
        hint: &'static str,
    },
}

#[derive(Debug)]
pub struct App {
    /// The name of the tool on the bot.
    pub id: &'static str,
    pub name: &'static str,
    /// What it does for the bot.
    pub line: &'static str,
    /// With a variable, `{}` is the blank.
    pub url: &'static str,
    pub variable: Variable,
    /// The server answers 401 and wants a sign-in in a browser.
    pub sign_in: bool,
    pub category: &'static str,
}

const fn app(
    id: &'static str,
    name: &'static str,
    category: &'static str,
    url: &'static str,
    line: &'static str,
) -> App {
    App {
        id,
        name,
        line,
        url,
        variable: Variable::None,
        sign_in: true,
        category,
    }
}

const DATADOG: [(&str, &str, &str); 7] = [
    ("US1", "US East", "datadoghq.com"),
    ("US3", "US West", "us3.datadoghq.com"),
    ("US5", "US Central", "us5.datadoghq.com"),
    ("EU", "Europe", "datadoghq.eu"),
    ("AP1", "Japan", "ap1.datadoghq.com"),
    ("AP2", "Australia", "ap2.datadoghq.com"),
    ("UK1", "United Kingdom", "uk1.datadoghq.com"),
];

const INTERCOM: [(&str, &str, &str); 2] = [
    ("US", "United States", "intercom.com"),
    ("EU", "Europe", "eu.intercom.com"),
];

pub static APPS: [App; 19] = [
    app(
        "vercel",
        "Vercel",
        "coding",
        "https://mcp.vercel.com",
        "Check deployments and read their logs",
    ),
    app(
        "sentry",
        "Sentry",
        "monitoring",
        "https://mcp.sentry.dev/mcp",
        "Look into errors and the events behind them",
    ),
    App {
        variable: Variable::Sites {
            label: "Datadog site",
            sites: &DATADOG,
        },
        ..app(
            "datadog",
            "Datadog",
            "monitoring",
            "https://mcp.{}/v1/mcp",
            "Search logs, metrics and monitors",
        )
    },
    app(
        "posthog",
        "PostHog",
        "monitoring",
        "https://mcp.posthog.com/mcp",
        "Query product analytics and feature flags",
    ),
    app(
        "cloudflare",
        "Cloudflare",
        "coding",
        "https://mcp.cloudflare.com/mcp",
        "Manage Workers, DNS and the rest of an account",
    ),
    app(
        "supabase",
        "Supabase",
        "coding",
        "https://mcp.supabase.com/mcp",
        "Query databases and manage projects",
    ),
    app(
        "neon",
        "Neon",
        "coding",
        "https://mcp.neon.tech/mcp",
        "Run SQL and manage Postgres branches",
    ),
    app(
        "netlify",
        "Netlify",
        "coding",
        "https://mcp.netlify.com/mcp",
        "Deploy sites and check their builds",
    ),
    App {
        variable: Variable::Host {
            label: "GitLab address (optional)",
            default: "gitlab.com",
            hint: "For self-managed or Dedicated. Leave empty for GitLab.com.",
        },
        ..app(
            "gitlab",
            "GitLab",
            "coding",
            "https://{}/api/v4/mcp",
            "Read and update issues and merge requests",
        )
    },
    App {
        sign_in: false,
        ..app(
            "context7",
            "Context7",
            "coding",
            "https://mcp.context7.com/mcp",
            "Current docs and examples for code libraries",
        )
    },
    app(
        "atlassian",
        "Atlassian",
        "docs",
        "https://mcp.atlassian.com/v2/mcp",
        "Jira issues and Confluence pages",
    ),
    app(
        "notion",
        "Notion",
        "docs",
        "https://mcp.notion.com/mcp",
        "Search, read and edit pages",
    ),
    app(
        "stripe",
        "Stripe",
        "sales",
        "https://mcp.stripe.com",
        "Look up payments, customers and subscriptions",
    ),
    app(
        "clickup",
        "ClickUp",
        "docs",
        "https://mcp.clickup.com/mcp",
        "Manage tasks, lists and docs",
    ),
    app(
        "airtable",
        "Airtable",
        "docs",
        "https://mcp.airtable.com/mcp",
        "Query and edit bases, tables and records",
    ),
    app(
        "todoist",
        "Todoist",
        "docs",
        "https://ai.todoist.net/mcp",
        "Add, sort and complete tasks",
    ),
    app(
        "zapier",
        "Zapier",
        "docs",
        "https://mcp.zapier.com/api/v1/connect",
        "Run actions in the apps you set up in Zapier",
    ),
    app(
        "granola",
        "Granola",
        "mail",
        "https://mcp.granola.ai/mcp",
        "Search meeting notes and transcripts",
    ),
    App {
        variable: Variable::Sites {
            label: "Intercom region",
            sites: &INTERCOM,
        },
        ..app(
            "intercom",
            "Intercom",
            "sales",
            "https://mcp.{}/mcp",
            "Search conversations, contacts and articles",
        )
    },
];

impl App {
    /// Its URL with the blank filled by `value`, or by the default for none.
    #[must_use]
    pub fn url_at(&self, value: &str) -> String {
        let default = match &self.variable {
            Variable::None => "",
            Variable::Sites { sites, .. } => sites.first().map_or("", |site| site.2),
            Variable::Host { default, .. } => default,
        };
        let value = if value.is_empty() { default } else { value };
        self.url.replacen("{}", value, 1)
    }

    /// The site or host that `url` is at, when that is not the default one.
    #[must_use]
    pub fn elsewhere(&self, url: &str) -> Option<String> {
        if url == self.url_at("") {
            return None;
        }
        match &self.variable {
            Variable::None => None,
            Variable::Sites { sites, .. } => sites
                .iter()
                .find(|site| url == self.url_at(site.2))
                .map(|site| site.0.to_owned()),
            Variable::Host { .. } => {
                let (before, after) = self.url.split_once("{}")?;
                let host = url.strip_prefix(before)?.strip_suffix(after)?;
                (!host.contains('/')).then(|| host.to_owned())
            }
        }
    }

    /// Whether what was searched for is in its name or in `line`, the words it is listed with.
    #[must_use]
    pub fn matches(&self, query: &str, line: &str) -> bool {
        let needle = query.trim().to_lowercase();
        needle.is_empty()
            || self.name.to_lowercase().contains(&needle)
            || line.to_lowercase().contains(&needle)
    }
}

/// A typed address as the host and port of a URL: a bare one, or a pasted http(s) URL whose path is dropped. Empty
/// for nothing typed; none for what has a user, another scheme, port 0 or is no host name.
#[must_use]
pub fn host_of(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return Some(String::new());
    }
    let lower = text.to_ascii_lowercase();
    let rest = if let Some((scheme, rest)) = lower.split_once("://") {
        (scheme == "http" || scheme == "https").then_some(rest)?
    } else {
        &lower
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (
            host,
            Some(port.parse::<u16>().ok().filter(|port| *port > 0)?),
        ),
        None => (authority, None),
    };
    let label = |label: &str| {
        !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    };
    if !host.split('.').all(label) {
        return None;
    }
    Some(port.map_or_else(|| host.to_owned(), |port| format!("{host}:{port}")))
}

#[cfg(test)]
mod tests {
    use super::{APPS, CATEGORIES, host_of};

    fn app(id: &str) -> &'static super::App {
        APPS.iter().find(|app| app.id == id).expect("listed")
    }

    #[test]
    fn the_catalog_fills_and_reads_back_sites_and_hosts() {
        assert!(APPS.iter().all(|app| {
            app.url_at("").starts_with("https://")
                && CATEGORIES.iter().any(|(id, _)| *id == app.category)
        }));
        let datadog = app("datadog");
        assert_eq!(datadog.url_at(""), "https://mcp.datadoghq.com/v1/mcp");
        assert_eq!(
            datadog
                .elsewhere(&datadog.url_at("datadoghq.eu"))
                .as_deref(),
            Some("EU")
        );
        let gitlab = app("gitlab");
        assert_eq!(gitlab.elsewhere("https://gitlab.com/api/v4/mcp"), None);
        assert_eq!(
            gitlab
                .elsewhere("https://git.example.com/api/v4/mcp")
                .as_deref(),
            Some("git.example.com")
        );
        assert!(gitlab.matches("MERGE", gitlab.line));
        assert!(!gitlab.matches("mail", gitlab.line));
    }

    #[test]
    fn a_typed_address_is_read_as_a_host() {
        assert_eq!(host_of("  ").as_deref(), Some(""));
        assert_eq!(
            host_of("Git.Example.com").as_deref(),
            Some("git.example.com")
        );
        assert_eq!(
            host_of("https://git.example.com:8443/a/b").as_deref(),
            Some("git.example.com:8443")
        );
        for bad in [
            "ssh://git.example.com",
            "user@git.example.com",
            "host:0",
            "a b",
            "..",
        ] {
            assert_eq!(host_of(bad), None, "{bad}");
        }
    }
}
