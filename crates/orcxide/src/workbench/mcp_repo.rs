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
use super::mcp_servers::reached;
use super::settings::Section;
use crate::bot_tool_oauth::Status;
use crate::bot_tools;
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;
use crate::mcp_inspection::{File, Read, files};

const STARTER: &str = "{\n  \"mcpServers\": {}\n}\n";

/// What the repository at `place` says of a server, beside what is said for all of them.
fn scope(server: &McpServer, place: &Path) -> Option<&'static str> {
    let has = |list: &[PathBuf]| list.iter().any(|one| one == place);
    if has(&server.except_directories) {
        Some("Off here")
    } else if has(&server.directories) {
        Some("Project override")
    } else {
        server.takes(place).then_some("Inherited")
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

/// What is wrong with a file as a whole, as its row says it, and in more words.
fn broken(read: &Read) -> Option<(&'static str, Option<String>)> {
    let said = |words: &'static str| Some(tr(words).to_owned());
    match read {
        Read::Servers(_) => None,
        Read::Unreadable => Some(("Unreadable", None)),
        Read::TooLarge => Some((
            "Invalid JSON",
            said("MCP config exceeds the inspection size limit."),
        )),
        Read::TooMany => Some((
            "Invalid JSON",
            said("MCP server collection exceeds the inspection limits."),
        )),
        Read::Invalid(error) => Some(("Invalid JSON", Some(error.clone()))),
    }
}

fn heading(said: &'static str) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(tr(said))
}

fn open_file(id: &'static str, at: usize, said: String, path: PathBuf) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .px_1()
        .cursor_pointer()
        .child(said)
        .on_click(move |_, _, cx| cx.open_with_system(&path))
}

impl Workbench {
    /// Ask the addresses of the servers what they want, so that a row can offer the sign-in or the key.
    pub(super) fn check_repository_servers(&mut self, window: &Window, cx: &mut Context<Self>) {
        let servers = self.agents.mcp_servers.iter();
        let asked: Vec<McpServer> = servers
            .filter(|server| !server.off && server.url.is_some())
            .cloned()
            .collect();
        for server in asked {
            self.check_server(server, false, window, cx);
        }
    }

    /// The servers of the settings, each switched on or off for the project at `repository`.
    pub(super) fn repository_servers(
        &self,
        repository: &Path,
        folder: bool,
        cx: &Context<Self>,
    ) -> Div {
        let rows = self
            .agents
            .mcp_servers
            .iter()
            .enumerate()
            .map(|(at, server)| self.repository_row(at, server, repository, folder, cx));
        let manage = button("mcp-repo-manage", tr("Manage global"), false, cx)
            .debug_selector(|| "mcp-repo-manage".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings.section = Section::McpServers;
                this.open_mcp_page(window, cx);
                cx.notify();
            }));
        let refresh = button("mcp-repo-refresh", tr("Refresh"), false, cx).on_click(cx.listener(
            |this, _, window, cx| {
                this.read_plugin_servers();
                this.check_repository_servers(window, cx);
                cx.notify();
            },
        ));
        let place = repository.to_owned();
        let said = if folder {
            "Add a server for this folder"
        } else {
            "Add a server for this repo"
        };
        let add = button("mcp-repo-add", tr(said), false, cx)
            .debug_selector(|| "mcp-repo-add".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_mcp_form_for(place.clone(), window, cx);
            }));
        div()
            .debug_selector(|| "repository-servers".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .child(heading("MCP servers"))
            .children(rows)
            .children(self.settings.mcp.said.clone())
            .child(div().flex().gap_2().child(add).child(manage).child(refresh))
    }

    /// One server of the settings in those of a project.
    fn repository_row(
        &self,
        at: usize,
        server: &McpServer,
        repository: &Path,
        folder: bool,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let on = !server.off && server.takes(repository);
        let (changed, place) = (server.clone(), repository.to_owned());
        let said = if folder {
            "On in this folder"
        } else {
            "On in this repo"
        };
        let switch = div()
            .id(("mcp-repo-switch", at))
            .debug_selector(move || format!("mcp-repo-switch-{at}"))
            .px_1()
            .cursor_pointer()
            .child(if on { "☑" } else { "☐" })
            .child(format!(" {}", tr(said)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let next = changed.with_place(&place, !on);
                this.put_server(&changed.name, Some(&next), cx);
                cx.notify();
            }));
        let shown = server.name.clone();
        let line = server
            .plugin
            .as_ref()
            .map_or_else(|| reached(server), |mark| mark.plugin.clone());
        let named = div()
            .id(("mcp-repo-server", at))
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .child(div().truncate().child(server.name.clone()))
            .child(div().truncate().text_color(muted).child(line))
            .children(
                self.sign_in_words(server)
                    .map(|said| div().text_color(muted).child(tr(said))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_server(&shown, window, cx);
            }));
        let signing = self.settings.mcp.signing.as_ref();
        let action = if signing.is_some_and(|signing| signing.of == server.name) {
            let cancel = button("mcp-repo-cancel-sign-in", tr("Cancel"), false, cx)
                .on_click(cx.listener(|this, _, _, cx| this.cancel_server_sign_in(cx)));
            let waiting = div().text_color(muted).child(tr("Finish in browser"));
            Some(div().flex().gap_2().child(waiting).child(cancel))
        } else {
            self.row_action(at, server, cx)
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(named)
            .children(scope(server, repository).map(|said| div().text_color(muted).child(tr(said))))
            .children(action)
            // One that is off for every agent is switched on where it is managed.
            .children((!server.off).then_some(switch))
    }

    /// How the sign-in of `server` stands, when there is something to say of it.
    fn sign_in_words(&self, server: &McpServer) -> Option<&'static str> {
        let signed = self
            .mcp_home_of(&server.name)
            .and_then(|home| bot_tools::sign_ins(&home).get(&server.name).copied());
        match signed {
            Some(Status::Lost) => Some("Sign in again"),
            Some(Status::SignedOut) => Some("Needs sign-in"),
            Some(Status::SignedIn | Status::Limited) => Some("Signed in"),
            None => self
                .mcp_needs_sign_in(&server.name)
                .then_some("Needs sign-in"),
        }
    }

    /// What the files of the project at `repository` say of MCP servers, in its settings.
    pub(super) fn repository_mcp(repository: &Path, folder: bool, cx: &Context<Self>) -> Div {
        let found = files(repository);
        let listing = found
            .iter()
            .any(|file| !matches!(&file.read, Read::Servers(servers) if servers.is_empty()));
        let section = div()
            .debug_selector(|| "repository-mcp".to_owned())
            .flex()
            .flex_col()
            .gap_1();
        if listing {
            Self::file_servers(section, repository, folder, &found, cx)
        } else {
            Self::no_file_servers(section, repository, &found, cx)
        }
    }

    /// The servers that the files define, and the files that cannot be read.
    fn file_servers(
        section: Div,
        repository: &Path,
        folder: bool,
        found: &[File],
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let title = if folder {
            "From this folder’s files"
        } else {
            "From this repo’s files"
        };
        let mut opens = Vec::new();
        let mut rows = Vec::new();
        for (at, file) in found.iter().enumerate() {
            let path = repository.join(file.path);
            let servers = match &file.read {
                Read::Servers(servers) => servers.as_slice(),
                _ => &[],
            };
            if !servers.is_empty() {
                let said = trf("Open {}", &[file.path]);
                opens.push(open_file("mcp-repo-open", at, said, path.clone()));
            }
            rows.extend(servers.iter().map(|server| {
                let line = server.detail.as_deref().map_or_else(
                    || div().child(file.path),
                    |detail| {
                        let lower = detail.to_ascii_lowercase();
                        let start = ["https://", "http://"]
                            .iter()
                            .find(|scheme| lower.starts_with(**scheme))
                            .map_or(0, |scheme| scheme.len());
                        div().child(format!("{} · {}", &detail[start..], file.path))
                    },
                );
                div()
                    .child(div().truncate().child(server.name.clone()))
                    .child(line.truncate().text_color(muted))
                    .children(
                        server
                            .issue
                            .map(|issue| div().text_color(danger).child(tr(issue))),
                    )
            }));
            if let Some((status, said)) = broken(&file.read) {
                let row = div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().truncate().child(format!(
                        "{} · {}",
                        tr(file.label),
                        file.path
                    )))
                    .child(div().text_color(danger).child(tr(status)))
                    .child(open_file(
                        "mcp-repo-open-broken",
                        at,
                        tr("Open").to_owned(),
                        path,
                    ));
                rows.push(
                    div()
                        .child(row)
                        .children(said.map(|said| div().text_color(danger).child(said))),
                );
            }
        }
        section
            .child(div().flex().gap_2().child(heading(title)).children(opens))
            .children(rows)
    }

    /// Without a server in any file: what there is, or the offer of an empty one.
    fn no_file_servers(section: Div, repository: &Path, found: &[File], cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = found.iter().enumerate().map(|(at, file)| {
            let said = format!("{} · {}: {}", tr(file.label), file.path, tr("No servers"));
            let path = repository.join(file.path);
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().text_color(muted).child(said))
                .child(open_file("mcp-repo-open", at, tr("Open").to_owned(), path))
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
        section
            .child(heading("MCP configs"))
            .children(rows)
            .children(none)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::create;
    use crate::mcp_inspection::{Read, files};

    #[test]
    fn the_files_of_a_repository_are_read_and_an_empty_one_is_never_written_over_one() {
        let root = std::env::temp_dir().join(format!("orcxide-mcprepo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".cursor")).expect("directory");
        assert_eq!(files(&root), []);
        fs::write(root.join(".cursor/mcp.json"), "{").expect("write");
        create(&root).expect("made");
        let found = files(&root);
        assert_eq!(found[0].read, Read::Servers(Vec::new()));
        assert_eq!(found[1].label, "Cursor");
        assert!(matches!(found[1].read, Read::Invalid(_)));
        fs::write(root.join(".mcp.json"), r#"{"mcpServers":{"web":{}}}"#).expect("write");
        assert!(create(&root).is_err());
        let Read::Servers(servers) = &files(&root)[0].read else {
            panic!("read");
        };
        assert_eq!(servers[0].issue, Some("Missing command or URL."));
        let _ = fs::remove_dir_all(&root);
    }
}
