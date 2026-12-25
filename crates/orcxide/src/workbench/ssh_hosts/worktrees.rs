// What is asked before a worktree on a host is removed follows Orca (https://github.com/stablyai/orca), commit
// 5958ef38f8c1:
//   src/renderer/src/components/sidebar/workspace-actions/deletion/delete-worktree-dialog-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Making and removing worktrees on a host.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::{
    Changes, Loss, NewWorktree, Removal, create_beside, list_with, loss_with, remove_with,
};

use super::{HostForm, Workbench};
use crate::i18n::{tr, trf};
use crate::remotes::{Over, Reach, Remote, clean};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::found_lines;

impl Workbench {
    pub(super) fn git_of(&self, host: &str) -> Option<Over> {
        Some(Over {
            reach: Reach::of(host, &self.hosts.targets),
            ssh: self.ssh()?,
        })
    }

    /// Ask for the name of a new workspace of a repository on a host.
    pub(in crate::workbench) fn ask_host_worktree(
        &mut self,
        remote: Remote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Name")));
        let start = cx
            .new(|cx| InputState::new(window, cx).placeholder(tr("The default branch when empty")));
        let events = [&name, &start].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.add_host_worktree(window, cx);
                }
            })
        });
        self.hosts.form = Some(HostForm::Worktree {
            remote,
            name,
            start,
            waiting: None,
            error: None,
            _events: events,
        });
        self.focus_host_form(window, cx);
        cx.notify();
    }

    pub(super) fn add_host_worktree(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let Some(HostForm::Worktree {
            remote,
            name,
            start,
            waiting: waiting @ None,
            error,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        let remote = remote.clone();
        let start = start.read(cx).value().trim().to_owned();
        let mut wanted = NewWorktree {
            name: name.read(cx).value().to_string(),
            start: Some(start).filter(|start| !start.is_empty()),
            branch: None,
            ..NewWorktree::default()
        };
        // Where it is made is decided by the host; only what its branch is called is shared.
        wanted.prefix = self.prefs.prefix();
        *error = None;
        *waiting = Some(ticket);
        cx.notify();
        let Some(git) = self.git_of(&remote.host) else {
            self.project_failed(tr("ssh is not installed").to_owned(), cx);
            return;
        };
        let making = cx.background_spawn(async move {
            // Beside the repository itself, also where a worktree of it is what was listed.
            let primary = list_with(&git, &remote.repository)?
                .into_iter()
                .next()
                .map_or_else(|| remote.repository.clone(), |first| first.path);
            create_beside(&git, &primary, &wanted)
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = making.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Listed again either way: the worktree may be there although the dialog was left.
                this.read_hosts(window, cx);
                let still = matches!(
                    &this.hosts.form,
                    Some(HostForm::Worktree { waiting, .. }) if *waiting == Some(ticket)
                );
                match made {
                    Ok(_) if still => this.close_host_form(window, cx),
                    Err(why) if still => this.project_failed(clean(&why.to_string()), cx),
                    Ok(_) => {}
                    Err(why) => this.sidebar.report(clean(&why.to_string())),
                }
            });
        })
        .detach();
    }

    /// Ask before a worktree on a host is removed, saying what goes with it.
    pub(in crate::workbench) fn ask_host_worktree_removal(
        &mut self,
        remote: Remote,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git_of(&remote.host) else {
            return;
        };
        let ticket = self.next_id();
        let looked_at = path.clone();
        let looking = cx.background_spawn(async move { loss_with(&git, &looked_at) });
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let mut asked = Confirmation::new(removal_title(&path), lines, Vec::new(), ticket, cx);
        asked.waiting = true;
        self.ask_confirmation(asked, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.say_host_loss(ticket, remote, path, found, window, cx);
            });
        })
        .detach();
    }

    /// Put what the host told in the question, when it is still the one that asked for it. Without an answer there
    /// is nothing to press but Cancel: what cannot be named is not removed.
    fn say_host_loss(
        &mut self,
        ticket: u64,
        remote: Remote,
        path: PathBuf,
        found: Result<Loss, orcxide_core::Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .confirmation
            .as_ref()
            .is_none_or(|c| c.ticket != ticket)
        {
            return;
        }
        let title = removal_title(&path);
        let shown = clean(&path.display().to_string());
        let mut lines = vec![Line::Text(format!("{} · {shown}", remote.host))];
        let choices = match found {
            Ok(loss) => {
                lines.push(Line::Text(
                    tr("Deletes this workspace from disk. Merged branches are deleted too.")
                        .to_owned(),
                ));
                lines.extend(cleaned(found_lines(Some(&loss))));
                let (_, terminals) = self.terminals_on(&remote.host, Some(&path), cx);
                lines.extend(listed(
                    "Terminals and agents that will be closed: {}",
                    &terminals,
                ));
                vec![Choice::new(
                    "remove",
                    "Remove",
                    true,
                    move |this, window, cx| {
                        let (remote, path, loss) = (remote.clone(), path.clone(), loss.clone());
                        this.remove_host_worktree(remote, path, loss, window, cx);
                    },
                )]
            }
            Err(error) => {
                lines.extend(found_lines(None));
                lines.push(Line::Text(clean(&error.to_string())));
                Vec::new()
            }
        };
        let asked = Confirmation::new(title, lines, choices, ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Remove it, if it still holds only what was named; else ask again.
    fn remove_host_worktree(
        &self,
        remote: Remote,
        path: PathBuf,
        named: Loss,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(git) = self.git_of(&remote.host) else {
            return;
        };
        let (repository, at) = (remote.repository.clone(), path.clone());
        let removing = cx.background_spawn(async move {
            if loss_with(&git, &at)? != named {
                return Ok(false);
            }
            // Only changes that the question named are thrown away.
            let changes = if named.changed.is_empty() && named.untracked.is_empty() {
                Changes::Keep
            } else {
                Changes::Discard
            };
            let how = Removal {
                delete_branch: true,
                changes,
                ..Removal::default()
            };
            remove_with(&git, &repository, &at, how).map(|_| true)
        });
        cx.spawn_in(window, async move |this, cx| {
            let removed: Result<bool, orcxide_core::Error> = removing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match removed {
                    Ok(true) => this.host_worktree_gone(&remote.host, &path, window, cx),
                    Ok(false) => this.ask_host_worktree_removal(remote, path, window, cx),
                    Err(why) => this.sidebar.report(clean(&why.to_string())),
                }
                this.read_hosts(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn host_worktree_gone(
        &mut self,
        host: &str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_host_view(|remote, at| remote.host == host && at == path);
        let (panes, _) = self.terminals_on(host, Some(path), cx);
        self.end_sessions(self.sessions_in(&panes));
        self.close_terminals(panes, window, cx);
    }
}

fn removal_title(path: &Path) -> String {
    let name = clean(&path.file_name().unwrap_or_default().to_string_lossy());
    trf("Remove {}?", &[&name])
}

/// The names of files on a host, without what would steer what shows them.
fn cleaned(lines: Vec<Line>) -> Vec<Line> {
    lines
        .into_iter()
        .map(|line| match line {
            Line::Item(text) => Line::Item(clean(&text)),
            other => other,
        })
        .collect()
}
