// What can be done with a changed file, committing and pushing follow Orca (https://github.com/stablyai/orca),
// commit 482c3f76:
//   src/main/ssh/git
//   src/renderer/src/components/right-sidebar/source-control
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Staging, committing, discarding and pushing on a host.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::*;
use orcxide_core::{Error, Git};

use super::Workbench;
use crate::i18n::{tr, trf};
use crate::remotes::{Over, clean};
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::dialog::button;

/// The two letters of `git status` for a path, and where a renamed file came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct State {
    index: char,
    tree: char,
    from: Option<String>,
}

impl State {
    const fn untracked(&self) -> bool {
        self.index == '?'
    }

    const fn conflicted(&self) -> bool {
        matches!(
            (self.index, self.tree),
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D')
        )
    }

    pub(super) const fn staged(&self) -> bool {
        !matches!(self.index, ' ' | '?')
    }

    pub(super) const fn unstaged(&self) -> bool {
        self.tree != ' '
    }
}

pub(super) type Status = BTreeMap<String, State>;

pub(super) fn status(git: &dyn Git, path: &Path) -> Result<Status, Error> {
    let arguments = ["status", "--porcelain=v1", "-z", "--untracked-files=all"];
    Ok(read(&git.run_lossy(path, &arguments)?))
}

fn read(said: &str) -> Status {
    let mut entries = said.split('\0');
    let mut status = Status::new();
    while let Some(entry) = entries.next() {
        let mut letters = entry.chars();
        let (Some(index), Some(tree), Some(' ')) = (letters.next(), letters.next(), letters.next())
        else {
            continue;
        };
        let renamed = matches!(index, 'R' | 'C') || matches!(tree, 'R' | 'C');
        let from = renamed.then(|| entries.next().map(str::to_owned)).flatten();
        let state = State { index, tree, from };
        status.insert(letters.as_str().to_owned(), state);
    }
    status
}

/// What discarding the unstaged changes of a file loses.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Loses {
    /// git does not have the file.
    File,
    /// What `git diff --numstat` says.
    Lines(String),
}

fn loses(git: &dyn Git, path: &Path, file: &str, state: &State) -> Result<Loses, Error> {
    if state.untracked() {
        return Ok(Loses::File);
    }
    let arguments = ["--literal-pathspecs", "diff", "--numstat", "--", file];
    Ok(Loses::Lines(git.run_lossy(path, &arguments)?))
}

fn warned(lost: &Loses) -> Vec<Line> {
    let Loses::Lines(numstat) = lost else {
        return vec![Line::Warning(
            tr("The file is deleted: git does not have it.").to_owned(),
        )];
    };
    let mut fields = numstat.split('\t');
    let (added, removed) = (fields.next(), fields.next());
    let counts = added.zip(removed).filter(|(added, _)| *added != "-");
    vec![Line::Warning(counts.map_or_else(
        || tr("Its changes are lost.").to_owned(),
        |(added, removed)| {
            trf(
                "Its unstaged changes are lost: {} added and {} removed lines",
                &<[&str; 2]>::from((added, removed)),
            )
        },
    ))]
}

/// Push the branch, to `origin` when it has nowhere to go yet.
fn push(git: &dyn Git, path: &Path) -> Result<(), Error> {
    let upstream = git.run(path, &["rev-parse", "--abbrev-ref", "@{u}"]);
    let arguments: &[&str] = if upstream.is_ok() {
        &["push"]
    } else {
        &["push", "--set-upstream", "origin", "HEAD"]
    };
    git.output(path, arguments).map(drop)
}

/// What is run on the host for a button.
#[derive(Debug, Clone)]
enum Act {
    Git(Vec<String>),
    Commit(String),
    Push,
}

impl Workbench {
    /// Run `act` in the workspace that is shown, and read the changes again.
    fn act_on_host(&mut self, act: Act, window: &Window, cx: &mut Context<Self>) {
        let Some((git, path)) = self.shown_on_host() else {
            return;
        };
        let Some(view) = &mut self.hosts.view else {
            return;
        };
        if view.working {
            return;
        }
        view.working = true;
        view.said = Some(tr("Working…").into());
        cx.notify();
        let key = (view.remote.host.clone(), path.clone());
        let doing = cx.background_spawn({
            let act = act.clone();
            async move {
                let done = match &act {
                    Act::Git(arguments) => {
                        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
                        git.output(&path, &arguments).map(drop)
                    }
                    Act::Commit(message) => git.output(&path, &["commit", "-m", message]).map(drop),
                    Act::Push => push(&git, &path),
                };
                done.map_err(|error| clean(&error.to_string()))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = doing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if done.is_ok()
                    && matches!(act, Act::Commit(_))
                    && let Some(message) = this.hosts.messages.get(&key)
                {
                    message.update(cx, |message, cx| {
                        message.set_value(String::new(), window, cx);
                    });
                }
                if let Some(view) = &mut this.hosts.view {
                    view.working = false;
                    view.said = match (done, &act) {
                        (Err(why), _) => Some(why.into()),
                        (Ok(()), Act::Commit(_)) => Some(tr("Committed").into()),
                        (Ok(()), Act::Push) => Some(tr("Pushed").into()),
                        (Ok(()), Act::Git(_)) => None,
                    };
                    this.read_host_list(window, cx);
                }
            });
        })
        .detach();
    }

    fn shown_on_host(&self) -> Option<(Over, PathBuf)> {
        let view = self.hosts.view.as_ref()?;
        Some((self.git_of(&view.remote.host)?, view.path.clone()))
    }

    fn stage(&mut self, file: &str, window: &Window, cx: &mut Context<Self>) {
        let arguments = ["--literal-pathspecs", "add", "--all", "--", file];
        self.act_on_host(Act::Git(arguments.map(str::to_owned).into()), window, cx);
    }

    fn unstage(&mut self, file: &str, state: &State, window: &Window, cx: &mut Context<Self>) {
        let arguments = ["--literal-pathspecs", "reset", "--quiet", "--", file];
        let mut arguments: Vec<String> = arguments.map(str::to_owned).into();
        arguments.extend(state.from.clone());
        self.act_on_host(Act::Git(arguments), window, cx);
    }

    /// Ask what is to be lost, then ask the user.
    fn ask_discard_on_host(&self, file: String, state: State, window: &Window, cx: &Context<Self>) {
        let Some((git, path)) = self.shown_on_host() else {
            return;
        };
        let asked =
            cx.background_spawn({
                let (file, state) = (file.clone(), state.clone());
                async move {
                    loses(&git, &path, &file, &state).map_err(|error| clean(&error.to_string()))
                }
            });
        cx.spawn_in(window, async move |this, cx| {
            let found = asked.await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Ok(lost) => this.confirm_discard_on_host(file, &state, &lost, window, cx),
                Err(why) => {
                    if let Some(view) = &mut this.hosts.view {
                        view.said = Some(why.into());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn confirm_discard_on_host(
        &mut self,
        file: String,
        state: &State,
        lost: &Loses,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.hosts.view.as_ref().map(|v| v.remote.host.clone()) else {
            return;
        };
        let mut lines = vec![Line::Text(clean(&format!("{host}: {file}")))];
        lines.extend(warned(lost));
        let arguments: &[&str] = if state.untracked() {
            &["--literal-pathspecs", "clean", "--force", "-d", "--"]
        } else {
            &["--literal-pathspecs", "checkout", "--"]
        };
        let mut arguments: Vec<String> = arguments.iter().map(|a| (*a).to_owned()).collect();
        arguments.push(file);
        let discard = Choice::new("discard", "Discard", true, move |this, window, cx| {
            this.act_on_host(Act::Git(arguments.clone()), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Discard changes").to_owned();
        let asked = Confirmation::new(title, lines, vec![discard], ticket, cx).answer_first();
        self.ask_confirmation(asked, window, cx);
    }

    fn commit_on_host(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(view) = &self.hosts.view else {
            return;
        };
        let key = (view.remote.host.clone(), view.path.clone());
        let message = self.hosts.messages.get(&key);
        let message = message.map(|input| input.read(cx).value().trim().to_owned());
        let Some(message) = message.filter(|message| !message.is_empty()) else {
            return;
        };
        self.act_on_host(Act::Commit(message), window, cx);
    }

    /// The buttons for the chosen file.
    pub(super) fn file_buttons(file: &str, state: &State, cx: &Context<Self>) -> Div {
        let mut buttons = div().flex().gap_2();
        if state.unstaged() {
            let file = file.to_owned();
            buttons = buttons.child(
                button("host-stage", tr("Stage"), false, cx)
                    .debug_selector(|| "host-stage".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.stage(&file, window, cx);
                    })),
            );
        }
        if state.staged() && !state.conflicted() {
            let (file, state) = (file.to_owned(), state.clone());
            buttons = buttons.child(
                button("host-unstage", tr("Unstage"), false, cx)
                    .debug_selector(|| "host-unstage".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.unstage(&file, &state, window, cx);
                    })),
            );
        }
        if state.unstaged() && !state.conflicted() {
            let (file, state) = (file.to_owned(), state.clone());
            buttons = buttons.child(
                button("host-discard", tr("Discard changes"), false, cx)
                    .debug_selector(|| "host-discard".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_discard_on_host(file.clone(), state.clone(), window, cx);
                    })),
            );
        }
        buttons
    }

    /// The message, and the buttons to commit and to push.
    pub(super) fn commit_row(message: Option<&Entity<TextareaState>>, cx: &Context<Self>) -> Div {
        let act = |id: &'static str, label: &'static str| {
            button(id, label, false, cx).debug_selector(move || id.to_owned())
        };
        div()
            .flex()
            .items_end()
            .gap_2()
            .children(message.map(|message| div().flex_1().child(Textarea::new(message))))
            .child(act("host-stage-all", tr("Stage all")).on_click(cx.listener(
                |this, _, window, cx| {
                    let arguments = ["add", "--all"].map(str::to_owned);
                    this.act_on_host(Act::Git(arguments.into()), window, cx);
                },
            )))
            .child(
                act("host-commit", tr("Commit")).on_click(cx.listener(|this, _, window, cx| {
                    this.commit_on_host(window, cx);
                })),
            )
            .child(
                act("host-push", tr("Push")).on_click(cx.listener(|this, _, window, cx| {
                    this.act_on_host(Act::Push, window, cx);
                })),
            )
    }
}

#[cfg(test)]
impl Workbench {
    pub(super) fn host_working(&self) -> bool {
        self.hosts.view.as_ref().is_some_and(|view| view.working)
    }

    pub(super) fn type_commit_message(
        &self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(message) = self.hosts.messages.values().next() {
            let text = text.to_owned();
            message.update(cx, |message, cx| message.set_value(text, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn what_git_says_of_a_path_is_read_with_where_a_renamed_one_came_from() {
        let status = read("R  new name\0old\0 M read.me\0?? a\0UU b\0");
        let new = &status["new name"];
        assert!(new.staged() && !new.unstaged());
        assert_eq!(new.from.as_deref(), Some("old"));
        assert!(!status["read.me"].staged() && status["read.me"].unstaged());
        assert!(status["a"].untracked() && !status["a"].staged());
        assert!(status["b"].conflicted());
    }
}
