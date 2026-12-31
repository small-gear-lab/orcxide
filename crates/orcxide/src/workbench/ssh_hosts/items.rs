//! A workspace on a host that is made for a task, an issue or a review: the dialog of a host takes it, its link is
//! kept beside the settings, and the card of the workspace names it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{Git, Link, LinkSource};

use super::super::hosts::on_host;
use super::{HostForm, Workbench};
use crate::i18n::tr;
use crate::remotes::{Remote, clean};
use crate::saved::OnHost;
use crate::workbench::linked_work;
use crate::workbench::name_search::name_for;

/// What a workspace on a host is made for.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct ForHost {
    pub(in crate::workbench) link: Link,
    pub(in crate::workbench) title: String,
    /// What is left unsent in the field of the agent that is started for it.
    pub(in crate::workbench) draft: String,
}

/// The links of the workspaces on hosts, by host and path.
type Kept = BTreeMap<String, Link>;

fn key(host: &str, path: &Path) -> String {
    format!("{host}\n{}", path.display())
}

/// The number of the review whose head the workspace is to start from.
fn review(link: &Link) -> Option<(crate::github::items::Kind, u64)> {
    use crate::github::items::Kind;
    let number = link.key.trim_start_matches(['#', '!']).parse().ok()?;
    let kind = if link.url.contains("/-/merge_requests/") {
        Kind::MergeRequest
    } else {
        Kind::Pull
    };
    (link.source == LinkSource::Pull).then_some((kind, number))
}

/// Get the commits of the review of `item` on the host, and say what the worktree starts from; `None` when it is for
/// no review.
pub(super) fn fetch_on_host(
    git: &dyn Git,
    repository: &Path,
    item: Option<&ForHost>,
) -> Result<Option<String>, orcxide_core::Error> {
    let Some((kind, number)) = item.and_then(|item| review(&item.link)) else {
        return Ok(None);
    };
    let (there, start) = crate::github::items::refs(kind, number);
    let wanted = format!("+{there}:refs/remotes/{start}");
    git.output(repository, &["fetch", "origin", &wanted])?;
    Ok(Some(start))
}

impl Workbench {
    /// Ask for the workspace on a host that `item` is worked on in.
    pub(in crate::workbench) fn ask_host_item(
        &mut self,
        remote: Remote,
        item: ForHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_host_worktree(remote, window, cx);
        if let Some(HostForm::Worktree {
            name, item: held, ..
        }) = &mut self.hosts.form
        {
            let value = name_for(&item.link, &item.title);
            name.update(cx, |input, cx| input.set_value(value, window, cx));
            *held = Some(Box::new(item));
        }
        cx.notify();
    }

    /// What the dialog of a host says it is made for, which can be taken off.
    pub(super) fn host_item_line(item: &ForHost, cx: &Context<Self>) -> Div {
        let text = format!("{} {}", linked_work::label(&item.link), clean(&item.title));
        div()
            .debug_selector(|| "host-item".to_owned())
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().truncate().child(text))
            .child(
                crate::workbench::dialog::button("host-item-remove", tr("Remove"), false, cx)
                    .debug_selector(|| "host-item-remove".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(HostForm::Worktree { item, .. }) = &mut this.hosts.form {
                            *item = None;
                            cx.notify();
                        }
                    })),
            )
    }

    /// Start the default agent in the new worktree at `path` with what it is made for in its field. Only the agents
    /// that orcxide starts on hosts can be.
    pub(super) fn start_for_host_item(
        &mut self,
        remote: &Remote,
        path: &Path,
        item: ForHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_host_link(&remote.host, path, Some(item.link));
        let default = self.default_agent_name();
        let launch = self
            .launches()
            .into_iter()
            .find(|launch| Some(&launch.name) == default.as_ref())
            .and_then(|launch| launch.id)
            .filter(|id| matches!(*id, "claude" | "codex"));
        let (Some(program), Some(ssh)) = (launch, self.ssh()) else {
            return;
        };
        let reach = self.reach(&remote.host);
        let there = Remote {
            repository: path.to_owned(),
            ..remote.clone()
        };
        let arguments = there.agent(
            &reach,
            program,
            &self.permitted(program),
            &crate::host_hooks::arguments(program),
        );
        // As the launches of the hosts are called.
        let name = format!("SSH: {program} on {}:{}", remote.host, path.display());
        let place = OnHost {
            host: remote.host.clone(),
            directory: Some(path.to_owned()),
            session: None,
            agent: Some(program.to_owned()),
        };
        self.start_agent(on_host(place, name, &ssh, arguments), window, cx);
        if !item.draft.is_empty() {
            self.draft_of_fork(item.draft, None, window, cx);
        }
    }

    fn host_links_file(&self) -> Option<PathBuf> {
        let files = self.settings.files.as_ref()?;
        Some(files.user.with_file_name("host-links.json"))
    }

    fn read_host_links(&self) -> Kept {
        self.host_links_file()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|written| serde_json::from_slice(&written).ok())
            .unwrap_or_default()
    }

    /// What the workspace at `path` of `host` was made for.
    pub(in crate::workbench) fn host_link(&self, host: &str, path: &Path) -> Option<Link> {
        self.hosts.kept_links.get(&key(host, path)).cloned()
    }

    /// Read the links that are kept, for the cards.
    pub(in crate::workbench) fn read_kept_host_links(&mut self) {
        self.hosts.kept_links = self.read_host_links();
    }

    /// Keep `link` for the workspace at `path` of `host`, or forget what was kept for it.
    pub(super) fn keep_host_link(&mut self, host: &str, path: &Path, link: Option<Link>) {
        let mut kept = self.read_host_links();
        let changed = match link {
            Some(link) => {
                kept.insert(key(host, path), link);
                true
            }
            None => kept.remove(&key(host, path)).is_some(),
        };
        if let Some(file) = self.host_links_file().filter(|_| changed) {
            let written = serde_json::to_vec_pretty(&kept)
                .map_err(std::io::Error::other)
                .and_then(|text| std::fs::write(file, text));
            if let Err(error) = written {
                self.sidebar.report(error.to_string());
            }
        }
        self.hosts.kept_links = kept;
    }

    /// The link of a card of a host, which opens it.
    pub(in crate::workbench) fn host_link_badge(
        &self,
        place: (usize, usize),
        host: &str,
        path: &Path,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let link = self.host_link(host, path)?;
        let (number, at) = place;
        Some(
            div()
                .id(("host-link", number * 1000 + at))
                .debug_selector(move || format!("host-link-{number}-{at}"))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(linked_work::label(&link))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&link.url);
                })),
        )
    }
}
