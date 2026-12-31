// The MCP configuration of a repository follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/mcp/configuration/mcp-config.ts
//   src/renderer/src/components/settings/repository/mcp/McpConfigSection.tsx
//   src/renderer/src/components/settings/repository/mcp/McpRepoServersSection.tsx (commit a89d54042)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a project says of MCP servers in its own files, and an empty file to say it in.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::Workbench;
use super::dialog::button;
use super::settings::Section;
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;

const CANDIDATES: [(&str, &str); 4] = [
    ("Workspace", ".mcp.json"),
    ("Cursor", ".cursor/mcp.json"),
    ("Claude", ".claude.json"),
    ("Claude workspace", ".claude/mcp.json"),
];

const STARTER: &str = "{\n  \"mcpServers\": {}\n}\n";

/// A file of a repository and the names of the servers it has; `None` when it cannot be read as such.
#[derive(Debug, PartialEq, Eq)]
struct File {
    label: &'static str,
    path: &'static str,
    servers: Option<Vec<String>>,
}

/// The files of `repository` that are there.
fn files(repository: &Path) -> Vec<File> {
    CANDIDATES
        .iter()
        .filter_map(|&(label, path)| {
            let text = fs::read_to_string(repository.join(path)).ok()?;
            let servers = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|whole| {
                    let servers = whole.get("mcpServers")?.as_object()?;
                    Some(servers.keys().cloned().collect())
                });
            Some(File {
                label,
                path,
                servers,
            })
        })
        .collect()
}

/// What the repository at `place` says of a server, beside what is said for all of them.
fn scope(server: &McpServer, place: &Path) -> &'static str {
    if server.except_directories.iter().any(|one| one == place) {
        "Off here"
    } else if server.directories.iter().any(|one| one == place) {
        "Project override"
    } else {
        "Inherited"
    }
}

/// Write an empty `.mcp.json` in `repository`; a file that is there is left as it is.
fn create(repository: &Path) -> std::io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(repository.join(".mcp.json"))?
        .write_all(STARTER.as_bytes())
}

impl Workbench {
    /// The servers of the settings, each switched on or off for the project at `repository`.
    pub(super) fn repository_servers(&self, repository: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = self
            .agents
            .mcp_servers
            .iter()
            .enumerate()
            .map(|(at, server)| {
                let on = !server.off && server.takes(repository);
                let (changed, place) = (server.clone(), repository.to_owned());
                let switch = div()
                    .id(("mcp-repo-switch", at))
                    .debug_selector(move || format!("mcp-repo-switch-{at}"))
                    .px_1()
                    .cursor_pointer()
                    .child(if on { "☑" } else { "☐" })
                    .child(format!(" {}", tr("On in this repo")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let next = changed.with_place(&place, !on);
                        this.put_server(&changed.name, Some(&next), cx);
                        cx.notify();
                    }));
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().truncate().child(server.name.clone()))
                    .children(
                        server
                            .plugin
                            .as_ref()
                            .map(|mark| div().text_color(muted).child(mark.plugin.clone())),
                    )
                    .child(div().text_color(muted).child(tr(scope(server, repository))))
                    // One that is off for every agent is switched on where it is managed.
                    .children((!server.off).then_some(switch))
            });
        let manage = button("mcp-repo-manage", tr("Manage global"), false, cx)
            .debug_selector(|| "mcp-repo-manage".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings.section = Section::McpServers;
                this.open_mcp_page(window, cx);
                cx.notify();
            }));
        let opens = files(repository).into_iter().enumerate().map(|(at, file)| {
            let path = repository.join(file.path);
            div()
                .id(("mcp-repo-open", at))
                .px_1()
                .cursor_pointer()
                .child(trf("Open {}", &[file.path]))
                .on_click(move |_, _, cx| cx.open_with_system(&path))
        });
        div()
            .debug_selector(|| "repository-servers".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("MCP servers")),
            )
            .children(rows)
            .child(div().flex().gap_2().child(manage).children(opens))
    }

    /// The "MCP configs" of the project at `repository`, in its settings.
    pub(super) fn repository_mcp(repository: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let found = files(repository);
        let rows = found.iter().map(|file| {
            let servers = match &file.servers {
                Some(servers) if servers.is_empty() => tr("No servers").to_owned(),
                Some(servers) => servers.join(", "),
                None => tr("Could not be read").to_owned(),
            };
            let said = format!("{} · {}: {servers}", tr(file.label), file.path);
            div().text_color(muted).child(said)
        });
        let none = found.is_empty().then(|| {
            let repository: PathBuf = repository.to_owned();
            let add = button("mcp-starter", tr("Create empty config"), false, cx)
                .debug_selector(|| "mcp-starter".to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(error) = create(&repository) {
                        let file = repository.join(".mcp.json").display().to_string();
                        this.sidebar.report(format!("{file}: {error}"));
                    }
                    cx.notify();
                }));
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(muted).child(tr(
                    "No MCP config found. Add an empty workspace config when you want this repo to define its own MCP servers.",
                )))
                .child(div().flex().child(add))
        });
        div()
            .debug_selector(|| "repository-mcp".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("MCP configs")),
            )
            .children(rows)
            .children(none)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{create, files};

    #[test]
    fn the_files_of_a_repository_are_read_and_an_empty_one_is_never_written_over_one() {
        let root = std::env::temp_dir().join(format!("orcxide-mcprepo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".cursor")).expect("directory");
        assert_eq!(files(&root), []);
        fs::write(root.join(".cursor/mcp.json"), "{").expect("write");
        create(&root).expect("made");
        let found = files(&root);
        assert_eq!(found[0].servers, Some(Vec::new()));
        assert_eq!((found[1].label, &found[1].servers), ("Cursor", &None));
        fs::write(root.join(".mcp.json"), r#"{"mcpServers":{"web":{}}}"#).expect("write");
        assert!(create(&root).is_err());
        assert_eq!(files(&root)[0].servers, Some(vec!["web".to_owned()]));
        let _ = fs::remove_dir_all(&root);
    }
}
