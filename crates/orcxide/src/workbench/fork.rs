//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/terminal-pane/session-fork/TerminalAgentSessionForkDialog.tsx`,
//! `src/renderer/src/components/terminal-pane/session-fork/terminal-agent-session-fork.ts`,
//! `src/renderer/src/components/terminal-pane/session-fork/terminal-agent-session-fork-launch.ts`,
//! `src/shared/agent-session/conversation-context/agent-session-fork-context.ts` and
//! `src/shared/agent-session/requests/agent-session-context-budget.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

//! "Fork Agent": a workspace of its own, from the branch of this one, whose agent is given what the pane shows as a
//! draft.

use std::path::PathBuf;
use std::process::Command;

use gpui_kit::*;
use orcxide_core::{Details, NewWorktree, slug};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::backend::Change;
use crate::i18n::{tr, trf};
use crate::layout::Id;

/// The most of what the pane shows that goes along, in characters.
const MOST: usize = 36_000;

/// What is to be gone on with in a new workspace.
#[derive(Debug, Clone)]
struct Fork {
    prompt: String,
    /// The key of the agent of the pane.
    agent: Option<String>,
    source: PathBuf,
}

/// What a terminal shows without control characters, with no more than three line ends in a row.
fn cleaned(captured: &str) -> String {
    let mut result = String::new();
    let mut ends = 0;
    for c in captured.replace("\r\n", "\n").chars() {
        match c {
            '\r' | '\n' => {
                if ends < 3 {
                    result.push('\n');
                }
                ends += 1;
            }
            '\t' => {
                result.push(c);
                ends = 0;
            }
            c if c.is_control() => {}
            c => {
                result.push(c);
                ends = 0;
            }
        }
    }
    result.trim().to_owned()
}

/// The end of `text`, with a line that says how much before it is left out.
fn bounded(text: String) -> String {
    let length = text.chars().count();
    if length <= MOST {
        return text;
    }
    let mut omitted = length - MOST;
    loop {
        let marker = format!("\n\n[Earlier terminal output omitted: {omitted} characters]\n\n");
        let kept = MOST - marker.chars().count();
        if length - kept == omitted {
            let tail: String = text.chars().skip(omitted).collect();
            return format!("{marker}{tail}");
        }
        omitted = length - kept;
    }
}

/// What the new agent is given, in Orca's words; nothing when the pane shows nothing.
fn prompt(captured: &str, source: &str, agent: Option<&str>) -> Option<String> {
    let transcript = bounded(cleaned(captured));
    if transcript.is_empty() {
        return None;
    }
    let longest = transcript.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(longest.unwrap_or(0).saturating_add(1).max(3));
    let mut lines = vec![
        "This is a fork of an existing orcxide agent session.".to_owned(),
        String::new(),
        "Use the captured transcript as background context for this new, independent session. Keep file edits and decisions independent from the original terminal unless I explicitly ask you to coordinate with it.".to_owned(),
        String::new(),
        format!("Source: {source}"),
    ];
    lines.extend(agent.map(|agent| format!("Original agent: {agent}")));
    lines.extend([
        String::new(),
        "Captured terminal transcript:".to_owned(),
        format!("{fence}text"),
        transcript,
        fence,
        String::new(),
        "Acknowledge that you have the forked context, then wait for my next instruction."
            .to_owned(),
    ]);
    Some(lines.join("\n"))
}

/// The first of `name`, `name-2`, `name-3`, … that none of `branches` has, also under a prefix.
fn free_name(name: &str, branches: &str) -> String {
    let taken = |name: &str| {
        let under = format!("/{name}");
        (branches.lines()).any(|branch| branch == name || branch.ends_with(&under))
    };
    let numbered = (2..100).map(|n| format!("{name}-{n}"));
    std::iter::once(name.to_owned())
        .chain(numbered)
        .find(|name| !taken(name))
        .unwrap_or_else(|| name.to_owned())
}

impl Workbench {
    /// Ask how the conversation of the pane is to be forked.
    pub(super) fn ask_fork(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.workspace().path.clone() else {
            self.tell_of_fork(
                tr("This workspace cannot be forked into a git worktree."),
                cx,
            );
            return;
        };
        let tabs = &self.workspace().tabs;
        let Some(tab) = tabs.iter().find(|tab| tab.layout.panes().contains(&pane)) else {
            return;
        };
        let Some(held) = self.panes.get(&pane) else {
            return;
        };
        let agent = tab
            .agent
            .clone()
            .filter(|_| self.agent_pane(tab) == Some(pane));
        let label = format!("{}:{pane}", tab.id);
        let captured = held.view.read(cx).retained_text();
        let name = agent.as_deref().and_then(|key| key.split(':').next());
        let Some(prompt) = prompt(&captured, &label, name) else {
            self.tell_of_fork(tr("No terminal context to fork"), cx);
            return;
        };
        let fork = Fork {
            prompt,
            agent,
            source,
        };
        let ticket = self.next_id();
        let copy = Choice::new("fork-copy", "Copy context", false, {
            let fork = fork.clone();
            move |this, _, cx| this.copy_fork(&fork, cx)
        })
        .aside();
        let create = Choice::new(
            "fork-create",
            "Create fork",
            false,
            move |this, window, cx| {
                this.create_fork(fork.clone(), window, cx);
            },
        );
        let lines = vec![
            Line::Text(tr("Create a top-level workspace fork and start a fresh agent tab with captured context.").to_owned()),
            Line::Heading(tr("Top-level fork").to_owned()),
            Line::Text(tr("The fork appears as its own workspace, not as a nested child. The new agent receives a bounded transcript as an editable draft.").to_owned()),
        ];
        let title = tr("Fork Agent Session").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![copy, create], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn tell_of_fork(&mut self, what: &str, cx: &mut Context<Self>) {
        self.sidebar.report(what.to_owned());
        cx.notify();
    }

    fn copy_fork(&mut self, fork: &Fork, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(fork.prompt.clone()));
        self.tell_of_fork(
            tr("Fork context copied. Launch an agent and paste it to start the fork."),
            cx,
        );
    }

    /// Make the workspace, from the branch of the source, under a name that no branch has.
    fn create_fork(&mut self, fork: Fork, window: &Window, cx: &mut Context<Self>) {
        let repository = self.sidebar.repository_of(Some(&fork.source));
        let found = (self.sidebar.projects.iter())
            .flat_map(|project| &project.worktrees)
            .find(|worktree| worktree.path == fork.source);
        let branch = found.and_then(|worktree| worktree.branch.clone());
        let (Some(repository), Some(branch)) = (repository, branch) else {
            self.tell_of_fork(
                tr("This workspace cannot be forked into a git worktree."),
                cx,
            );
            return;
        };
        let details = self.details_of(&fork.source);
        let shown = details.name.unwrap_or_else(|| branch.clone());
        let mut name = slug(&format!("{shown}-fork"));
        if name.is_empty() {
            "session-fork".clone_into(&mut name);
        }
        let listing = cx.background_spawn({
            let repository = repository.clone();
            async move {
                let mut git = Command::new("git");
                git.arg("-C").arg(repository);
                git.args(["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
                let said = git.output().map_or_default(|done| done.stdout);
                String::from_utf8_lossy(&said).into_owned()
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let branches = listing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let wanted = NewWorktree {
                    name: free_name(&name, &branches),
                    start: Some(branch),
                    ..NewWorktree::default()
                };
                this.make_fork(repository, wanted, fork, &shown, window, cx);
            });
        })
        .detach();
    }

    fn make_fork(
        &mut self,
        repository: PathBuf,
        wanted: NewWorktree,
        fork: Fork,
        shown: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let display = trf("Fork of {}", &[shown]).chars().take(120).collect();
        let change = Change::Create {
            repository: repository.clone(),
            wanted,
        };
        self.change(change, window, cx, move |this, result, window, cx| {
            let Ok(path) = result else {
                return;
            };
            let details = Details {
                name: Some(display),
                ..Details::default()
            };
            let change = Change::Details {
                path: path.clone(),
                details,
            };
            this.change(change, window, cx, |_, _, _, _| {});
            let launch =
                (this.launches().into_iter()).find(|l| l.key.is_some() && l.key == fork.agent);
            match launch {
                Some(_) => {
                    this.sidebar.fork_draft = Some((path.clone(), fork.prompt.clone()));
                    this.sidebar
                        .report(tr("Top-level session fork opened in a new workspace").to_owned());
                }
                // No agent to start: what was to be given to it is left on the clipboard.
                None => this.copy_fork(&fork, cx),
            }
            this.start_worktree(repository, path, launch, None, window, cx);
        });
    }

    /// What is to be typed, unsent, for the agent that just started in the shown workspace.
    pub(super) fn take_fork_draft(&mut self) -> Option<String> {
        let shown = self.workspace().path.clone()?;
        self.sidebar
            .fork_draft
            .take_if(|(path, _)| *path == shown)
            .map(|(_, draft)| draft)
    }
}

#[cfg(test)]
mod tests {
    use super::{MOST, bounded, cleaned, free_name, prompt};

    #[test]
    fn what_a_pane_shows_is_cleaned_bounded_and_fenced() {
        assert_eq!(cleaned("a\r\n\n\n\n\nb\u{7}\n"), "a\n\n\nb");
        let long = "x".repeat(MOST + 100);
        let kept = bounded(long);
        assert_eq!(kept.chars().count(), MOST);
        assert!(
            kept.starts_with("\n\n[Earlier terminal output omitted: "),
            "{kept:.60}"
        );
        assert_eq!(prompt("  \n ", "1:2", None), None);
        let said = prompt("```rust", "1:2", Some("claude")).expect("a prompt");
        assert!(said.contains("Original agent: claude"), "{said}");
        assert!(said.contains("````text\n```rust\n````"), "{said}");
    }

    #[test]
    fn a_fork_gets_a_name_that_no_branch_has() {
        assert_eq!(free_name("a-fork", "main\n"), "a-fork");
        assert_eq!(
            free_name("a-fork", "main\nme/a-fork\na-fork-2\n"),
            "a-fork-3"
        );
    }
}
