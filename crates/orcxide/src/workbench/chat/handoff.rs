// Moving a conversation between a terminal and a chat, and its words, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/renderer/src/components/tab-bar/session-actions/CliChatResumeMenuItem.tsx
//   src/shared/agent-launch/startup/agent-resume-argv.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Resume in New Chat" takes the conversation of an agent in a terminal into a structured chat, and the terminal
//! closes. "Open a copy in terminal" forks the conversation of a structured chat into the agent's own interface,
//! and the chat goes on.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use orcxide_core::{Session, add_resume_arguments};

use super::Chat;
use crate::i18n::{tr, trf};
use crate::launch::Launch;
use crate::status::{keep_session, session_file};
use crate::workbench::{Id, Workbench};

/// A conversation of Claude Code or Codex on this computer, and where it is.
pub(in crate::workbench) struct Held {
    pane: Id,
    agent: String,
    thread: String,
    /// It is a structured chat, else the agent's own interface in a terminal.
    pub(in crate::workbench) structured: bool,
}

fn base(agent: &str) -> &str {
    agent.split(':').next().unwrap_or(agent)
}

/// Make the command of an agent one that copies the conversation `thread`, as Orca does.
fn copy_arguments(arguments: &mut Vec<String>, agent: &str, thread: &str) {
    add_resume_arguments(arguments, agent, thread);
    if base(agent) == "claude" {
        arguments.push("--fork-session".to_owned());
    } else if let Some(verb) = arguments.iter_mut().rev().nth(1) {
        "fork".clone_into(verb);
    }
}

impl Workbench {
    /// The conversation of the tab `id`, when it can be moved.
    pub(in crate::workbench) fn held_conversation(&self, id: Id) -> Option<Held> {
        let tab = self.workspace().tabs.iter().find(|tab| tab.id == id)?;
        let status = tab.status_file.as_deref()?;
        let agent = tab.agent.clone()?;
        if tab.host.is_some()
            || !matches!(base(&agent), "claude" | "codex")
            || crate::acp::marker(status).exists()
        {
            return None;
        }
        let thread = std::fs::read_to_string(session_file(status)).ok()?;
        let thread = thread.trim().to_owned();
        (!thread.is_empty()).then(|| Held {
            pane: self.agent_pane(tab).unwrap_or_default(),
            structured: crate::structured::marker(status).exists(),
            agent,
            thread,
        })
    }

    /// The button of a structured chat that opens a copy of its conversation in a terminal.
    pub(super) fn terminal_copy_button(chat: &Chat, cx: &Context<Self>) -> Option<Button> {
        crate::structured::marker(&chat.status_file)
            .exists()
            .then(|| {
                let pane = chat.pane;
                Button::new("open-terminal-copy")
                    .debug_selector(|| "open-terminal-copy".to_owned())
                    .ghost()
                    .xsmall()
                    .label(tr("Open a copy in terminal"))
                    .tooltip(tr("This chat keeps its own session and any running work."))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let tabs = &this.workspace().tabs;
                        let tab = tabs.iter().find(|tab| tab.layout.panes().contains(&pane));
                        if let Some(id) = tab.map(|tab| tab.id) {
                            this.copy_to_terminal(id, window, cx);
                        }
                    }))
            })
    }

    /// The command that starts the agent of `held`; says why when there is none.
    fn launch_of(&mut self, held: &Held, cx: &mut Context<Self>) -> Option<Launch> {
        let launches = self.launches();
        let found = launches
            .into_iter()
            .find(|l| l.key.as_deref() == Some(&held.agent));
        if found.is_none() {
            self.sidebar
                .report(trf("{} is not installed", &[&held.agent]));
            cx.notify();
        }
        found
    }

    /// Start `launch` where the pane `pane` works.
    fn start_at(
        &mut self,
        mut launch: Launch,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.directory_of_pane(pane, cx);
        if let Some(directory) = directory.filter(|d| d.is_dir()) {
            self.show_holder(&directory, window, cx);
            launch.directory = Some(directory);
        }
        self.start_launch(launch, true, window, cx);
    }

    /// Take the conversation of the terminal tab `id` into a structured chat, and close the terminal.
    pub(in crate::workbench) fn resume_in_chat(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(held) = self.held_conversation(id).filter(|h| !h.structured) else {
            return;
        };
        let Some(mut launch) = self.launch_of(&held, cx) else {
            return;
        };
        if !crate::structured::go_on_in(&mut launch, &self.hook_program, &held.thread, None) {
            return;
        }
        self.leave_chat(window, cx);
        self.start_at(launch, held.pane, window, cx);
        // Which conversation it goes on with is known before the agent says so.
        if let Some(file) = self.tab().and_then(|tab| tab.status_file.as_deref()) {
            let _ = keep_session(file, base(&held.agent), &held.thread);
        }
        self.close_pane(held.pane, window, cx);
        self.toggle_chat(window, cx);
    }

    /// Whether a structured chat of this window holds the conversation of one of these panes.
    fn held_by_a_chat(&self, panes: &[Id]) -> bool {
        panes.iter().any(|&id| {
            let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
            let tab = tabs.into_iter().find(|t| t.layout.panes().contains(&id));
            let of_pane = self.panes.get(&id).and_then(|p| p.status_file.as_ref());
            of_pane
                .or_else(|| tab.and_then(|t| t.status_file.as_ref()))
                .is_some_and(|file| crate::structured::marker(file).exists())
        })
    }

    /// Go on with a past conversation of Claude Code or Codex as a chat, or in the agent's own interface. One that a
    /// chat holds is copied into the terminal, and the chat goes on, as in Orca.
    pub(in crate::workbench) fn resume_on(
        &mut self,
        account: Option<&str>,
        session: &Session,
        chat: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = account.map_or_else(
            || session.agent.to_owned(),
            |account| format!("{}:{account}", session.agent),
        );
        let (agent, thread) = (agent.as_str(), session.id.as_str());
        let open = self.panes_of_session(session);
        let directory = session.directory.clone();
        let launches = self.launches();
        let found = launches
            .into_iter()
            .find(|l| l.key.as_deref() == Some(agent));
        let Some(mut launch) = found else {
            self.sidebar.report(trf("{} is not installed", &[agent]));
            cx.notify();
            return;
        };
        let copied = !chat && self.held_by_a_chat(&open);
        if chat {
            if !crate::structured::go_on_in(&mut launch, &self.hook_program, thread, None) {
                return;
            }
        } else if copied {
            copy_arguments(&mut launch.arguments, agent, thread);
        } else {
            add_resume_arguments(&mut launch.arguments, agent, thread);
        }
        if let Some(directory) = directory.filter(|d| d.is_dir()) {
            self.show_holder(&directory, window, cx);
            launch.directory = Some(directory);
        }
        self.start_launch(launch, true, window, cx);
        if !copied {
            // Which conversation it goes on with is known before the agent says so.
            if let Some(file) = self.tab().and_then(|tab| tab.status_file.as_deref()) {
                let _ = keep_session(file, base(agent), thread);
            }
        }
        if chat {
            self.toggle_chat(window, cx);
        }
    }

    /// Open a copy of the conversation of the structured chat of the tab `id` in a terminal.
    pub(in crate::workbench) fn copy_to_terminal(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(held) = self.held_conversation(id).filter(|h| h.structured) else {
            self.sidebar
                .report(tr("There is no conversation to copy yet.").to_owned());
            cx.notify();
            return;
        };
        let Some(mut launch) = self.launch_of(&held, cx) else {
            return;
        };
        copy_arguments(&mut launch.arguments, &held.agent, &held.thread);
        self.leave_chat(window, cx);
        self.start_at(launch, held.pane, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::copy_arguments;

    #[test]
    fn a_copy_forks_the_conversation() {
        let mut claude = vec!["--x".to_owned()];
        copy_arguments(&mut claude, "claude", "c1");
        assert_eq!(claude, ["--x", "--resume", "c1", "--fork-session"]);
        let mut codex = Vec::new();
        copy_arguments(&mut codex, "codex:work", "t1");
        assert_eq!(codex, ["fork", "t1"]);
    }
}
