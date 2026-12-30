// Home Chat, one lasting chat for each bot, follows Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/main/bots/bot-home-lifecycle.ts (opened as it is while it belongs to the agent, else replaced)
//   src/main/bots/bot-chat-session.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Home Chat of a bot: opened by clicking it, and told what is of no other chat.

use std::fs;

use gpui_kit::*;
use orcxide_core::{Bot, ChatNotes, HomeChat};

use super::Workbench;
use super::bot_items::To;
use crate::cli::handover::Why;
use crate::groups::Item;
use crate::status::{conversation, keep_session, session_file};

impl Workbench {
    /// The tab of the shown home that holds the chat.
    pub(super) fn home_tab(&self, home: &HomeChat) -> Option<usize> {
        self.workspace().tabs.iter().position(|tab| {
            let Some(file) = tab.status_file.as_deref() else {
                return false;
            };
            // A tab that went on to another conversation is followed before this is asked.
            home.tab.as_deref() == Some(file)
                || home.session.as_deref().is_some_and(|id| {
                    fs::read_to_string(session_file(file)).is_ok_and(|said| said.trim() == id)
                })
        })
    }

    /// Put the tab of each bot's Home Chat at the head of its strip, under the name "Home".
    // As `pinned-home-tab.ts` and `pinned-home-order.ts` of `src/renderer/src` of Orca
    // (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
    // licenses/orca-MIT.txt.
    pub(super) fn pin_homes(&mut self) {
        let mut pinned = std::collections::BTreeSet::new();
        for bot in &self.bots.list {
            let Some(home) = Self::home_of(bot) else {
                continue;
            };
            let workspaces = self.workspaces.iter_mut();
            for workspace in workspaces.filter(|w| w.path.as_ref() == Some(&bot.home)) {
                let found = workspace.tabs.iter().find(|tab| {
                    tab.status_file.as_deref().is_some_and(|file| {
                        home.tab.as_deref() == Some(file)
                            || home
                                .session
                                .as_deref()
                                .is_some_and(|id| conversation(file).as_deref() == Some(id))
                    })
                });
                if let Some(id) = found.map(|tab| tab.id) {
                    workspace.groups.lead(Item::Terminal(id));
                    pinned.insert(id);
                }
            }
        }
        self.bots.pinned_homes = pinned;
    }

    /// The Home Chat of `bot`, unless it is of another agent than the bot has now, or was deleted.
    pub(super) fn home_of(bot: &Bot) -> Option<HomeChat> {
        let home = HomeChat::read(&bot.home)?;
        let notes = ChatNotes::read(&bot.home).unwrap_or_default();
        let deleted = home.session.as_deref().is_some_and(|id| notes.removed(id));
        (home.agent == bot.settings.agent && !deleted).then_some(home)
    }

    fn keep_home(&mut self, bot: &Bot, home: &HomeChat) {
        if let Err(error) = home.write(&bot.home) {
            self.sidebar
                .report(format!("{}: {error}", bot.home.display()));
        }
    }

    /// Show the Home Chat of `bot`, whose home is the shown workspace: its tab, else it is continued, else a new one
    /// is started.
    pub(super) fn open_home_chat(
        &mut self,
        bot: &Bot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What opens here is pinned at once, not at the next look.
        cx.defer_in(window, |this, _, cx| {
            this.pin_homes();
            cx.notify();
        });
        let kept = Self::home_of(bot);
        if let Some(at) = kept.as_ref().and_then(|home| self.home_tab(home)) {
            self.show_tab(at, window, cx);
            return;
        }
        if kept.is_some_and(|home| self.resume_home(bot, home, window, cx)) {
            return;
        }
        // A bot from before it had a Home Chat keeps the chat it has open.
        if HomeChat::read(&bot.home).is_none()
            && let Some((at, file)) =
                self.workspace()
                    .tabs
                    .iter()
                    .enumerate()
                    .find_map(|(at, t)| {
                        t.agent.as_ref()?;
                        Some((at, t.status_file.clone()?))
                    })
        {
            let home = HomeChat {
                agent: bot.settings.agent.clone(),
                tab: Some(file),
                session: None,
            };
            self.keep_home(bot, &home);
            self.show_tab(at, window, cx);
            return;
        }
        self.start_home_chat(bot, None, window, cx);
    }

    /// Continue the recorded conversation of the Home Chat; whether there was one to continue.
    fn resume_home(
        &mut self,
        bot: &Bot,
        mut home: HomeChat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = home.session.clone() else {
            return false;
        };
        // It goes on in the home that is shown, wherever the bot works.
        let Some(mut launch) = self.bot_launch(bot) else {
            return false;
        };
        let (agents, orcxide) = (&self.agents, &self.hook_program);
        crate::acp::resume_in(&mut launch, agents, orcxide, &home.agent, &session);
        self.start_launch(launch, true, window, cx);
        // Which conversation it goes on with is known before the agent says so.
        if let Some(file) = self.tab().and_then(|tab| tab.status_file.as_deref()) {
            let agent = home.agent.split(':').next().unwrap_or(&home.agent);
            let _ = keep_session(file, agent, &session);
        }
        home.tab = self.tab().and_then(|tab| tab.status_file.clone());
        self.keep_home(bot, &home);
        true
    }

    /// Start a new chat as the Home Chat of `bot`; whether its agent was there to start.
    pub(super) fn start_home_chat(
        &mut self,
        bot: &Bot,
        first: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let replaced = HomeChat::read(&bot.home);
        if !self.start_bot_chat(bot, first, window, cx) {
            return false;
        }
        let home = HomeChat {
            agent: bot.settings.agent.clone(),
            tab: self.tab().and_then(|tab| tab.status_file.clone()),
            session: None,
        };
        self.keep_home(bot, &home);
        if let Some(replaced) = replaced {
            self.hand_over_runs(
                bot,
                replaced.session.as_deref(),
                replaced.tab.as_deref(),
                Why::Replaced,
            );
        }
        true
    }

    /// As `bot new-chat` asks: a new Home Chat, in the home of the bot.
    pub(super) fn new_home_chat(
        &mut self,
        home: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bot) = self.bot_of(Some(&home)) else {
            return;
        };
        self.show_workspace(Some(home), window, cx);
        self.start_home_chat(&bot, None, window, cx);
    }

    /// Where the Home Chat of `bot` can be typed to now.
    pub(super) fn home_chat_of(&self, bot: &Bot, cx: &App) -> To {
        let kept = Self::home_of(bot);
        self.chat_of(kept.and_then(|home| home.tab).as_ref(), cx)
    }

    /// Say `words` in the Home Chat of `bot`, whose home is the shown workspace; whether they were given to an agent.
    pub(super) fn say_to_home(
        &mut self,
        bot: &Bot,
        words: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.home_chat_of(bot, cx) {
            To::Pane(view) => {
                if !view.read(cx).say(&self.reader(None), &one_line(words)) {
                    return false;
                }
                if let Some(at) = Self::home_of(bot).and_then(|home| self.home_tab(&home)) {
                    self.show_tab(at, window, cx);
                }
                true
            }
            To::Later => false,
            To::Gone => {
                if let Some(home) = Self::home_of(bot)
                    && self.resume_home(bot, home, window, cx)
                    && let Some(name) = self.tab().and_then(|tab| tab.name.clone())
                {
                    self.paste_when_ready(words.to_owned(), name, window, cx);
                    return true;
                }
                self.start_home_chat(bot, Some(words), window, cx)
            }
        }
    }

    /// Keep the conversation of each Home Chat: its agent tells of it after it started, and of another after `/new`.
    pub(super) fn follow_home_chats(&mut self) {
        let homes: Vec<(Bot, HomeChat)> = self
            .bots
            .list
            .iter()
            .filter_map(|bot| Some((bot.clone(), HomeChat::read(&bot.home)?)))
            .collect();
        for (bot, mut home) in homes {
            let said = home
                .tab
                .as_deref()
                .and_then(|file| fs::read_to_string(session_file(file)).ok());
            let said = said
                .map(|id| id.trim().to_owned())
                .filter(|id| !id.is_empty());
            if said.is_some() && said != home.session {
                home.session = said;
                self.keep_home(&bot, &home);
            }
        }
        self.pin_homes();
    }
}

/// The words on one line, so that no part of them is entered by itself.
pub(super) fn one_line(words: &str) -> String {
    let parts = words
        .split(char::is_control)
        .filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_lines_of_what_is_typed_stay_apart() {
        assert_eq!(super::one_line("stand.\n\nThen\ttell"), "stand. Then tell");
    }
}
