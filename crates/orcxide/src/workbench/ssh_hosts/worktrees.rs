// What is asked before a worktree on a host is removed follows Orca (https://github.com/stablyai/orca), commit
// 5958ef38f8c1:
//   src/renderer/src/components/sidebar/workspace-actions/deletion/delete-worktree-dialog-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Making and removing worktrees on a host.

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::{
    Changes, Hooks, Loss, NewWorktree, Removal, create_beside_noting, loss_with, remove_with,
};

use super::environment::{HostAsked, archive, carry_over, hooks_of, key_of, primary_of};
use super::items::fetch_on_host;
use super::{HostForm, Workbench};
use crate::i18n::{tr, trf};
use crate::remotes::{Over, Remote, clean};
use crate::workbench::confirm::{Choice, Confirmation, Line, listed};
use crate::workbench::removal::found_lines;

impl Workbench {
    pub(in crate::workbench) fn git_of(&self, host: &str) -> Option<Over> {
        Some(Over {
            reach: self.reach(host),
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
        let ticket = self.next_id();
        self.read_host_repository(&remote, ticket, window, cx);
        // The branches that are offered follow what is typed.
        cx.observe(&start, |_, _, cx| cx.notify()).detach();
        let (choices, problem) = self.host_choices(&remote, ticket);
        self.hosts.form = Some(HostForm::Worktree {
            remote,
            name,
            start,
            choices: Box::new(choices),
            item: None,
            waiting: None,
            error: problem,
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
            choices,
            item,
            waiting: waiting @ None,
            error,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        let remote = remote.clone();
        let item = item.as_deref().cloned();
        let start = start.read(cx).value().trim().to_owned();
        let mut wanted = NewWorktree {
            name: name.read(cx).value().to_string(),
            start: Some(start).filter(|start| !start.is_empty()),
            branch: None,
            ..NewWorktree::default()
        };
        // Where it is made is decided by the host; only what its branch is called is shared.
        wanted.prefix = self.prefs.prefix();
        let setup = choices.setup;
        let chosen = choices.preset.as_ref();
        let preset = choices
            .presets
            .iter()
            .find(|preset| Some(&preset.name) == chosen);
        if let Some(preset) = preset {
            wanted.sparse.clone_from(&preset.directories);
        }
        *error = None;
        *waiting = Some(ticket);
        cx.notify();
        let Some(git) = self.git_of(&remote.host) else {
            self.project_failed(tr("ssh is not installed").to_owned(), cx);
            return;
        };
        let repository = remote.repository.clone();
        let making = cx.background_spawn(async move {
            // Beside the repository itself, also where a worktree of it is what was listed.
            let primary = primary_of(&git, &repository)?;
            // A workspace for a review starts from it, unless another start was typed.
            if wanted.start.is_none() {
                wanted.start = fetch_on_host(&git, &primary, item.as_ref())?;
            }
            let (made, notice) = create_beside_noting(&git, &primary, &wanted)?;
            // The worktree is made; what could not be carried into it or read of it does not undo that.
            let problems = carry_over(&git, &primary, &made.path);
            let hooks = hooks_of(&git, &primary, &made.path);
            Ok::<_, orcxide_core::Error>((primary, made.path, problems, hooks, notice, item))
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
                    Ok((primary, path, problems, hooks, notice, item)) => {
                        if let Some(notice) = notice {
                            // The host is not fetched from here, so there is nothing to try again with.
                            this.tell_of_base(None, notice);
                        }
                        if still {
                            this.close_host_form(window, cx);
                        }
                        if !problems.is_empty() {
                            this.sidebar.report(problems.join("\n"));
                        }
                        match hooks {
                            Ok(hooks) => {
                                let host = HostAsked {
                                    remote: remote.clone(),
                                    primary,
                                    loss: None,
                                };
                                let made = path.clone();
                                this.start_host_worktree(host, path, hooks, setup, window, cx);
                                if let Some(item) = item {
                                    this.start_for_host_item(&remote, &made, item, window, cx);
                                }
                            }
                            Err(why) => this.sidebar.report(why),
                        }
                    }
                    Err(why) if still => this.project_failed(clean(&why.to_string()), cx),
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
                let terminals = self.terminals_anywhere_on(&remote.host, Some(&path), cx);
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

    /// Read what the repository asks to run before the worktree goes, and remove it then, or ask first.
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
        let reading = cx.background_spawn(async move {
            let primary =
                primary_of(&git, &repository).map_err(|error| clean(&error.to_string()))?;
            hooks_of(&git, &primary, &at).map(|hooks| (primary, hooks))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read: Result<(PathBuf, Hooks), String> = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok((primary, hooks)) if hooks.archive.is_some() => {
                        // Only what runs now is asked about.
                        let hooks = Hooks {
                            agent_waits_for_setup: false,
                            archive: hooks.archive,
                            ..Hooks::default()
                        };
                        if this.host_trusts(&remote, &hooks) {
                            this.remove_host_now(remote, path, named, hooks.archive, window, cx);
                        } else {
                            let key = key_of(&remote);
                            let asked = HostAsked {
                                remote,
                                primary,
                                loss: Some(named),
                            };
                            let how = Some(Removal::default());
                            this.ask_host_commands(key, path, hooks, how, asked);
                        }
                    }
                    Ok(_) => this.remove_host_now(remote, path, named, None, window, cx),
                    // What cannot be read might have said what to keep.
                    Err(why) => this.sidebar.report(why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The user's answer to the commands of a repository on a host: run them, or go on without them.
    pub(in crate::workbench) fn answer_host_commands(
        &mut self,
        asked: HostAsked,
        path: PathBuf,
        hooks: Hooks,
        run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if run && !self.accept_host_commands(&asked.remote, &hooks) {
            return;
        }
        match asked.loss {
            Some(named) => {
                let script = hooks.archive.filter(|_| run);
                self.remove_host_now(asked.remote, path, named, script, window, cx);
            }
            None if run => self.run_host_hooks(&asked, &path, &hooks, window, cx),
            None => {}
        }
    }

    /// Remove it, if it still holds only what was named; else ask again. `script` is run first.
    fn remove_host_now(
        &self,
        remote: Remote,
        path: PathBuf,
        named: Loss,
        script: Option<String>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(git) = self.git_of(&remote.host) else {
            return;
        };
        let (repository, at) = (remote.repository.clone(), path.clone());
        let looked = named.clone();
        let removing = cx.background_spawn(async move {
            if loss_with(&git, &at)? != looked {
                return Ok(Outcome::Changed);
            }
            if let Some(script) = script {
                let primary = primary_of(&git, &repository)?;
                if let Err(why) = archive(&git, &primary, &at, &script) {
                    return Ok(Outcome::Failed(why));
                }
            }
            // Only changes that the question named are thrown away.
            let changes = if looked.changed.is_empty() && looked.untracked.is_empty() {
                Changes::Keep
            } else {
                Changes::Discard
            };
            let how = Removal {
                delete_branch: true,
                changes,
                ..Removal::default()
            };
            remove_with(&git, &repository, &at, how).map(|_| Outcome::Removed)
        });
        cx.spawn_in(window, async move |this, cx| {
            let removed: Result<Outcome, orcxide_core::Error> = removing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match removed {
                    Ok(Outcome::Removed) => {
                        this.host_worktree_gone(&remote.host, &path, window, cx);
                    }
                    Ok(Outcome::Changed) => {
                        this.ask_host_worktree_removal(remote.clone(), path, window, cx);
                    }
                    Ok(Outcome::Failed(why)) => {
                        this.ask_removal_without_archive(
                            remote.clone(),
                            path,
                            named,
                            &why,
                            window,
                            cx,
                        );
                    }
                    Err(why) => this.sidebar.report(clean(&why.to_string())),
                }
                this.read_hosts(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The archive script failed: the worktree stays, unless the user has it removed without that.
    fn ask_removal_without_archive(
        &mut self,
        remote: Remote,
        path: PathBuf,
        named: Loss,
        why: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ticket = self.next_id();
        let title = removal_title(&path);
        let shown = clean(&path.display().to_string());
        let mut lines = vec![
            Line::Text(format!("{} · {shown}", remote.host)),
            Line::Text(clean(why)),
        ];
        lines.extend(cleaned(found_lines(Some(&named))));
        let anyway = Choice::new("remove", "Remove", true, move |this, window, cx| {
            let (remote, path, named) = (remote.clone(), path.clone(), named.clone());
            this.remove_host_now(remote, path, named, None, window, cx);
        });
        let asked = Confirmation::new(title, lines, vec![anyway], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn host_worktree_gone(
        &mut self,
        host: &str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_host_view(|remote, at| remote.host == host && at == path);
        self.keep_host_link(host, path, None);
        let going = self.going_on_host(host, Some(path), cx);
        self.close_going(going, window, cx);
    }
}

/// How an attempt to remove a worktree of a host ended.
enum Outcome {
    Removed,
    /// It holds something else than what was named.
    Changed,
    /// The archive script failed.
    Failed(String),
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
