// The words of forking from a response follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/messages/actions/NativeChatForkAction.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Going back to a message of a chat, and forking from a response: each starts the agent on a new conversation that
//! holds what came before. The conversation it is made from is left as it is.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::checkpoints::Preview;
use orcxide_core::{
    Aside, CodexRewindError, Message, Until, branch_conversation, rewind_codex, session_file_of,
};

use super::Chat;
use crate::groups::Side;
use crate::i18n::{tr, trf};
use crate::status::session_file;
use crate::workbench::{Id, Workbench};

/// Whether this is the last words of the agent in a turn that is over.
fn ends_answer(messages: &[Message], index: usize, working: bool) -> bool {
    let answer = |message: &Message| message.said() && !message.from_user;
    let prompt = |message: &Message| message.said() && message.from_user;
    if !messages.get(index).is_some_and(answer) {
        return false;
    }
    for later in &messages[index + 1..] {
        if prompt(later) {
            return true;
        }
        if answer(later) {
            return false;
        }
    }
    !working
}

/// How many messages are no longer in a conversation that ends before the message at `index`.
fn left_behind(messages: &[Message], index: usize) -> usize {
    messages[index..].iter().filter(|m| m.said()).count()
}

/// The rollout that a thread of the Codex of `home` goes on in.
fn session_file_of_thread(home: &std::path::Path, thread: &str) -> Option<std::path::PathBuf> {
    let roots = orcxide_core::Roots {
        codex: home.to_owned(),
        ..orcxide_core::Roots::under(home)
    };
    session_file_of(&roots, "codex", thread)
}

fn rewind_refused(error: &CodexRewindError) -> String {
    let said = match error {
        CodexRewindError::NotPaginated => {
            "This older Codex chat can't go back to an earlier message. Start a new chat to use Rewind to here."
        }
        CodexRewindError::Unsupported => "This chat can't go back to an earlier message.",
        CodexRewindError::Refused(_) => "The agent couldn't go back to this message.",
        CodexRewindError::Failed(_) => {
            "orcxide couldn't go back to this message. Check the conversation before continuing."
        }
    };
    tr(said).to_owned()
}

impl Workbench {
    fn branches(chat: &Chat, message: &Message) -> bool {
        chat.kind() == "claude" && message.record.is_some() && message.said()
    }

    /// Whether a new chat can be forked from the response at `index`.
    fn forks(chat: &Chat, index: usize) -> bool {
        let Some(message) = chat.messages.get(index) else {
            return false;
        };
        if chat.kind() == "codex" {
            // Its own app server forks a thread, which only a structured chat talks to.
            return chat.host.is_none()
                && message.said()
                && turn_of(&chat.messages, index).is_some()
                && crate::structured::marker(&chat.status_file).exists();
        }
        Self::branches(chat, message)
    }

    /// Whether the chat can go back to before the message at `index`.
    pub(super) fn rewinds(chat: &Chat, index: usize, message: &Message) -> bool {
        if chat.kind() == "codex" {
            // Codex takes back a turn of its own, the first one too. Of an older thread the row says why not.
            return chat.host.is_none()
                && message.from_user
                && message.said()
                && (message.record.is_some() || chat.unrewindable.is_some());
        }
        // Nothing comes before the first words of a conversation.
        let before = &chat.messages[..index];
        let cleared = before
            .iter()
            .rposition(|m| m.aside == Some(Aside::ContextCleared));
        let first = cleared.map_or(index == 0 && !chat.more, |at| at + 1 == index);
        Self::branches(chat, message) && message.from_user && !first
    }

    /// Why the chat cannot be rewound now, which its rows say.
    pub(super) fn no_rewind(chat: &Chat) -> Option<&'static str> {
        chat.unrewindable
            .or_else(|| Self::works(chat).then_some("Available when chat is idle"))
    }

    /// What can be done from the message at `index`: to go back to it, or to fork from it.
    pub(super) fn branch_actions(chat: &Chat, index: usize, cx: &Context<Self>) -> Option<Div> {
        let message = chat.messages.get(index)?;
        let button = |id: &'static str, label: &'static str| {
            Button::new((id, index))
                .debug_selector(move || format!("{id}-{index}"))
                .ghost()
                .xsmall()
                .label(tr(label))
        };
        let action = if message.from_user {
            if !Self::rewinds(chat, index, message) {
                return None;
            }
            let rewind =
                button("rewind", "Rewind").on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_rewind(index, window, cx);
                }));
            match chat.unrewindable {
                Some(why) => rewind.disabled(true).tooltip(tr(why)),
                None => rewind,
            }
        } else if Self::forks(chat, index) && ends_answer(&chat.messages, index, Self::works(chat))
        {
            button("fork", "Fork from this response")
                .tooltip(tr(
                    "The new chat includes this whole response, up to the end of its turn.",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.branch(index, Until::TurnEnd, None, window, cx);
                }))
        } else {
            return None;
        };
        Some(div().flex().justify_end().opacity(0.6).child(action))
    }

    /// Ask before the chat goes back to before the message at `index`.
    pub(super) fn ask_rewind(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = &self.chat else {
            return;
        };
        if let Some(why) = Self::no_rewind(chat) {
            self.sidebar.report(tr(why).to_owned());
            cx.notify();
            return;
        }
        let lost = left_behind(&chat.messages, index);
        let lost = if lost == 1 {
            tr("1 message leaves the conversation.").to_owned()
        } else {
            trf("{} messages leave the conversation.", &[&lost.to_string()])
        };
        self.ask_rewind_with_files(index, lost, window, cx);
    }

    /// Go back to before the message at `index`, and put the files back as `files` says once that is done.
    pub(super) fn rewind(
        &mut self,
        index: usize,
        files: Option<Preview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .chat
            .as_ref()
            .is_some_and(|chat| chat.kind() == "codex")
        {
            self.rewind_codex_chat(index, files, window, cx);
        } else if self.branch(index, Until::Before, None, window, cx)
            && let Some(files) = files
        {
            Self::restore_files(files, window, cx);
        }
    }

    /// Have Codex take the thread of the chat back to before the turn of the message at `index`, then start it
    /// anew on the thread, with the words in the field.
    fn rewind_codex_chat(
        &mut self,
        index: usize,
        files: Option<Preview>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &self.chat else {
            return;
        };
        let Some(message) = chat.messages.get(index) else {
            return;
        };
        let (Some(turn), Some((file, _))) = (message.record.clone(), chat.read.as_ref()) else {
            return;
        };
        let (agent, pane): (String, Id) = (chat.agent.clone(), chat.pane);
        let words = message.text.clone();
        let file = file.clone();
        let Some(thread) = std::fs::read_to_string(session_file(&chat.status_file))
            .ok()
            .map(|id| id.trim().to_owned())
        else {
            return;
        };
        let launch = self
            .launches()
            .into_iter()
            .find(|l| l.key.as_deref() == Some(&agent));
        let home = self.chat_roots(&agent).map(|roots| roots.codex);
        let (Some(launch), Some(home)) = (launch, home) else {
            self.sidebar
                .report(tr("This chat can't go back to an earlier message.").to_owned());
            cx.notify();
            return;
        };
        // A server that Codex shares between its terminals would go on with the thread as it was.
        if crate::codex_server::is_served(&home) {
            self.sidebar
                .report(tr("This chat can't go back to an earlier message.").to_owned());
            cx.notify();
            return;
        }
        let directory = self.directory_of_pane(pane, cx);
        let mut codex = vec![launch.program.to_string_lossy().into_owned()];
        let own = launch.arguments.len().min(launch.head);
        codex.extend_from_slice(&launch.arguments[..own]);
        let environment = launch.environment;
        self.care.rewinding = Some(pane);
        let asked = cx.background_spawn(async move {
            // What the chat shows must be the thread that is taken back.
            if session_file_of_thread(&home, &thread).as_deref() != Some(file.as_path()) {
                return Err(CodexRewindError::Refused(String::new()));
            }
            rewind_codex(&codex, &environment, &home, &thread, &turn).map(|()| thread)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = asked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.care.rewinding = None;
                let thread = match done {
                    Ok(thread) => thread,
                    Err(error) => {
                        this.sidebar.report(rewind_refused(&error));
                        cx.notify();
                        return;
                    }
                };
                if this.chat.as_ref().is_some_and(|chat| chat.pane == pane) {
                    this.leave_chat(window, cx);
                }
                if let Some(files) = files {
                    Self::restore_files(files, window, cx);
                }
                if !this.resume(&agent, &thread, directory, window, cx) {
                    return;
                }
                this.close_pane(pane, window, cx);
                this.toggle_chat(window, cx);
                this.fill_composer(words, window, cx);
            });
        })
        .detach();
    }

    /// Take `/fork`, `/btw` and `/side` of a structured chat, which neither agent takes over its own protocol: a
    /// new chat with the conversation up to its last finished response, that is asked what follows the command.
    /// The chat that they are said in goes on as it was. False when the words are no such command.
    pub(in crate::workbench) fn fork_command(
        &mut self,
        words: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let structured = |chat: &&Chat| crate::structured::marker(&chat.status_file).exists();
        let Some(chat) = self.chat.as_ref().filter(structured) else {
            return false;
        };
        let (name, rest) = words.split_once(char::is_whitespace).unwrap_or((words, ""));
        let question = rest.trim();
        let asks = match name {
            "/fork" if question.is_empty() => None,
            "/btw" | "/side" if !question.is_empty() => Some(question.to_owned()),
            _ => return false,
        };
        let busy = Self::works(chat);
        let last = (0..chat.messages.len()).rev().find(|&at| {
            Self::forks(chat, at)
                && !chat.messages[at].from_user
                && ends_answer(&chat.messages, at, busy)
        });
        let Some(last) = last else {
            self.sidebar
                .report(tr("There is no finished response to fork from yet.").to_owned());
            cx.notify();
            return true;
        };
        self.fill_composer(String::new(), window, cx);
        self.branch(last, Until::TurnEnd, asks, window, cx);
        true
    }

    fn fill_composer(&self, words: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = &self.chat {
            let input = chat.composer.input.clone();
            input.update(cx, |input, cx| input.set_value(words, window, cx));
        }
    }

    /// Fork the thread of a structured chat of Codex up to the end of the turn of the response at `index`, in a new
    /// tab, or beside the chat when it is asked `prompt` there.
    fn fork_codex(
        &mut self,
        index: usize,
        prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(chat) = &self.chat else {
            return false;
        };
        let (agent, pane): (String, Id) = (chat.agent.clone(), chat.pane);
        let turn = turn_of(&chat.messages, index).map(str::to_owned);
        let thread = std::fs::read_to_string(session_file(&chat.status_file));
        let launch = self
            .launches()
            .into_iter()
            .find(|l| l.key.as_deref() == Some(&agent));
        let (Some(turn), Ok(thread), Some(mut launch)) = (turn, thread, launch) else {
            self.sidebar
                .report(trf("The conversation could not be copied: {}", &[&agent]));
            cx.notify();
            return false;
        };
        let beside = prompt.is_some();
        launch.prompt = prompt;
        if !crate::structured::go_on_in(&mut launch, &self.hook_program, thread.trim(), Some(&turn))
        {
            return false;
        }
        let directory = self.directory_of_pane(pane, cx);
        self.leave_chat(window, cx);
        if let Some(directory) = directory.filter(|d| d.is_dir()) {
            self.show_holder(&directory, window, cx);
            launch.directory = Some(directory);
        }
        self.start_launch(launch, true, window, cx);
        if beside {
            self.put_beside(pane, window, cx);
        }
        self.toggle_chat(window, cx);
        true
    }

    /// Move the pane that was just opened to the right of `pane`.
    fn put_beside(&mut self, pane: Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(opened) = self.active_pane() {
            self.move_pane(opened, pane, Side::Right, window, cx);
        }
    }

    /// The mark over the field while what is written asks a side chat.
    pub(super) fn side_mark(chat: &Chat, cx: &App) -> Option<Div> {
        let draft = chat.composer.input.read(cx).value();
        let asks = ["/btw ", "/side "].iter().any(|command| {
            let start = draft.get(..command.len());
            start.is_some_and(|start| start.eq_ignore_ascii_case(command))
        });
        (asks && crate::structured::marker(&chat.status_file).exists()).then(|| {
            div()
                .debug_selector(|| "side-chat-mark".to_owned())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(Icon::new(IconName::MessageSquare).size_3())
                .child(tr("Side chat"))
        })
    }

    /// Start the agent of the chat on its conversation up to the message at `index`, in a new tab. A rewind ends the
    /// agent it was, and puts the words it went back to into the field.
    fn branch(
        &mut self,
        index: usize,
        until: Until,
        prompt: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A question beside the chat opens beside it.
        let beside = until == Until::TurnEnd && prompt.is_some();
        let Some(chat) = &self.chat else {
            return false;
        };
        if chat.kind() == "codex" {
            return self.fork_codex(index, prompt, window, cx);
        }
        let Some((message, (file, _))) = chat.messages.get(index).zip(chat.read.as_ref()) else {
            return false;
        };
        let Some(record) = &message.record else {
            return false;
        };
        let (agent, pane): (String, Id) = (chat.agent.clone(), chat.pane);
        let words = message.text.clone();
        let session = match branch_conversation(file, record, until) {
            Ok(session) => session,
            Err(error) => {
                let said = trf(
                    "The conversation could not be copied: {}",
                    &[&error.to_string()],
                );
                self.sidebar.report(said);
                cx.notify();
                return false;
            }
        };
        // The copy of a structured chat is one too.
        if let Some(chat) = &self.chat
            && let Err(error) = crate::structured::carry_over(&agent, &chat.status_file, &session)
        {
            self.sidebar.report(trf(
                "The conversation could not be copied: {}",
                &[&error.to_string()],
            ));
        }
        let directory = self
            .panes
            .get(&pane)
            .and_then(|pane| pane.view.read(cx).working_directory());
        self.leave_chat(window, cx);
        if !self.resume_with(&agent, &session, directory, prompt, window, cx) {
            return false;
        }
        if until == Until::Before {
            self.close_pane(pane, window, cx);
        }
        if beside {
            self.put_beside(pane, window, cx);
        }
        self.toggle_chat(window, cx);
        if until == Until::Before {
            self.fill_composer(words, window, cx);
        }
        true
    }
}

/// The turn of Codex that holds the message at `index`: that of the last message before it that names one.
fn turn_of(messages: &[Message], index: usize) -> Option<&str> {
    let until = messages.get(..=index)?;
    let asked = until.iter().rev().find(|m| m.from_user && m.said())?;
    asked.record.as_deref()
}

#[cfg(test)]
mod tests {
    use orcxide_core::Message;

    use super::{ends_answer, left_behind};

    fn said(from_user: bool) -> Message {
        Message {
            from_user,
            text: "words".to_owned(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        }
    }

    #[test]
    fn a_response_ends_with_its_turn_and_a_rewind_counts_what_goes() {
        let messages = [true, false, false, true, false].map(said);
        let ends = |working| {
            (0..5)
                .filter(|&i| ends_answer(&messages, i, working))
                .collect()
        };
        let over: Vec<usize> = ends(false);
        assert_eq!(over, [2, 4]);
        let busy: Vec<usize> = ends(true);
        assert_eq!(busy, [2]);
        assert_eq!(left_behind(&messages, 3), 2);
    }
}
