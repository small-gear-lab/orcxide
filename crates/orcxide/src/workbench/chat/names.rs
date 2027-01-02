// When a chat is named, and by whom, follows Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/native-chat/structured-chat-naming.ts
//   src/main/native-chat/conversation-naming/structured-chat-automatic-generation.ts
//   src/main/native-chat/conversation-naming/structured-chat-provider-name.ts
// and what Antigravity writes, at commit b776a4d281:
//   src/shared/source-control/ai/generation/chat-agent-naming-path.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The name of the tab of a chat: its first message, then the title its agent saves, or what the agent of the
//! "Chat name" recipe writes where one is set.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::*;
use orcxide_core::AGENTS;
use orcxide_core::source_ai::{
    ActionId, DEFAULT_TEMPLATE, Recipe, generated_name, name_prompt, name_seed, render,
};

use super::super::{Id, Tab, Workbench};
use crate::launch::command_of;
use crate::said::first_request;
use crate::status::Status;

/// How long is waited before the name is asked for again.
const RETRIES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(4)];

/// Whether the recipe says who writes the names, in place of the agent that saves a title itself.
fn custom(recipe: &Recipe) -> bool {
    let said = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.trim().is_empty());
    said(&recipe.agent)
        || said(&recipe.arguments)
        || said(&recipe.model)
        || recipe
            .template
            .as_deref()
            .is_some_and(|template| template.trim() != DEFAULT_TEMPLATE)
}

/// Whether `agent` is Antigravity and the recipe leaves the writing to the agent of the chat.
fn left_to_agy(agent: Option<&str>, recipe: &Recipe) -> bool {
    let none = |value: &Option<String>| value.as_deref().is_none_or(|v| v.trim().is_empty());
    agent.and_then(|agent| agent.split(':').next()) == Some("antigravity")
        && recipe.named_agent().is_none()
        && none(&recipe.arguments)
}

/// What is to be done for the name of one tab.
struct Wanted {
    tab: Id,
    file: PathBuf,
    /// The agent of the chat, which writes the name where the recipe names none.
    agent: Option<String>,
    directory: Option<PathBuf>,
    name: Option<String>,
    own: Option<String>,
}

impl Workbench {
    /// Name the chats whose first message came in, and take the titles of those whose turn ended.
    pub(in crate::workbench) fn follow_names(&mut self, cx: &Context<Self>) -> bool {
        let mut wanted = Vec::new();
        for workspace in &self.workspaces {
            // Chats of bots have the names of the bots.
            let of_bot = workspace
                .path
                .as_ref()
                .is_some_and(|path| self.bots.list.iter().any(|bot| &bot.home == path));
            if of_bot {
                continue;
            }
            for tab in &workspace.tabs {
                // What a worker does is named by what it was asked to do.
                let works_for_another = tab.layout.panes().into_iter().any(|pane| {
                    let session = self.panes.get(&pane).and_then(|held| held.session);
                    session.is_some_and(|session| {
                        let workers = self.workers();
                        workers.iter().any(|w| w.terminal == Some(session))
                    })
                });
                if tab.custom_title.is_some() || works_for_another {
                    continue;
                }
                let Some(file) = tab.status_file.clone() else {
                    continue;
                };
                let chat = tab
                    .layout
                    .panes()
                    .into_iter()
                    .find_map(|pane| self.chat_in(pane));
                if chat.is_none() && !crate::acp::marker(&file).exists() {
                    continue;
                }
                wanted.push(Wanted {
                    tab: tab.id,
                    agent: Self::chat_agent(tab),
                    directory: workspace.path.clone().or_else(|| {
                        let held = self.panes.get(&tab.active)?;
                        held.view.read(cx).working_directory()
                    }),
                    name: tab.chat_name.clone(),
                    own: chat.and_then(|chat| chat.named.clone()),
                    file,
                });
            }
        }
        let mut changed = false;
        for wanted in wanted {
            changed |= self.name_chat(wanted, cx);
        }
        changed
    }

    fn name_chat(&mut self, wanted: Wanted, cx: &Context<Self>) -> bool {
        let Some(request) = first_request(&wanted.file) else {
            return false;
        };
        let Some(seed) = name_seed(&request) else {
            return false;
        };
        let repository = wanted
            .directory
            .as_deref()
            .and_then(|path| self.sidebar.repository_holding(path));
        let recipe = self
            .ai
            .config
            .recipe(ActionId::ConversationName, repository.as_deref());
        let automatic = self.prefs.chat.auto_name;
        match &wanted.name {
            None => {
                self.set_chat_name(wanted.tab, seed.clone());
                // Antigravity saves no title, and is asked for one only where the owner said so: it costs quota.
                let agy = left_to_agy(wanted.agent.as_deref(), &recipe);
                let asked = if agy {
                    self.prefs.chat.antigravity_chat_naming
                } else {
                    custom(&recipe)
                };
                if automatic && asked {
                    self.write_name(wanted, &request, seed, &recipe, cx);
                }
                true
            }
            // Only a name made of the first message gives way, and only to a title the agent saved itself.
            Some(name) if automatic && *name == seed && !custom(&recipe) => {
                let done = Status::read(&wanted.file) == Some(Status::Done);
                let own = wanted.own.as_deref().and_then(generated_name);
                match own {
                    Some(own) if done && own != *name => {
                        self.set_chat_name(wanted.tab, own);
                        true
                    }
                    _ => false,
                }
            }
            Some(_) => false,
        }
    }

    /// How `agy` is asked for a title; none where it is not installed.
    fn agy_naming(&self) -> Option<(crate::acp::naming::Task, OsString)> {
        let agy = self.settings.accounts.agy.of.clone()?;
        let data = agy.vault.parent()?.to_owned();
        let search = self
            .agent_path
            .clone()
            .or_else(|| std::env::var_os("PATH"))?;
        let agent = AGENTS.iter().find(|agent| agent.id == "antigravity")?;
        let own = self.agents.settings.get("antigravity");
        let command = own.and_then(|settings| settings.command.as_deref());
        let (program, head) = command_of(agent, command, &search)?;
        let mut command = vec![program.to_string_lossy().into_owned()];
        command.extend(head);
        command.push("acp".to_owned());
        let variables = [("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), "true".to_owned())];
        let task = crate::acp::naming::Task {
            command,
            variables: variables.into(),
            agy,
            data,
            admin: PathBuf::from("/etc/antigravity/admin_settings.json"),
        };
        Some((task, search))
    }

    fn set_chat_name(&mut self, tab: Id, name: String) {
        let mut tabs = self.workspaces.iter_mut().flat_map(|w| &mut w.tabs);
        if let Some(tab) = tabs.find(|t: &&mut Tab| t.id == tab) {
            tab.chat_name = Some(name);
        }
    }

    /// Ask for the name of the chat, and take it unless the tab was named meanwhile.
    fn write_name(
        &mut self,
        wanted: Wanted,
        request: &str,
        seed: String,
        recipe: &Recipe,
        cx: &Context<Self>,
    ) {
        let tab = wanted.tab;
        // A terminal may tell no directory; the name does not depend on one.
        let directory = wanted.directory.unwrap_or_else(std::env::temp_dir);
        if !self.care.naming.insert(tab) {
            return;
        }
        let repository = self.sidebar.repository_holding(&directory);
        let mut writer = self.writer(ActionId::ConversationName, repository.as_deref());
        if left_to_agy(wanted.agent.as_deref(), recipe) {
            let Some((task, search)) = self.agy_naming() else {
                self.care.naming.remove(&tab);
                return;
            };
            writer.by_agy(task, search);
        } else if recipe.named_agent().is_none()
        // Where the recipe names no agent, the one of the chat writes.
            && let Some(agent) = wanted.agent
        {
            writer.by_agent(agent);
        }
        let base = name_prompt(request);
        let template = recipe.template.as_deref().unwrap_or(DEFAULT_TEMPLATE);
        let prompt = render(template, &[("basePrompt", &base), ("firstPrompt", request)]);
        cx.spawn(async move |this, cx| {
            let mut retries = RETRIES.into_iter();
            let name = loop {
                let (writer, directory, prompt) =
                    (writer.clone(), directory.clone(), prompt.clone());
                let asked = cx
                    .background_spawn(async move { writer.ask(&directory, &prompt) })
                    .await;
                match asked.ok().as_deref().and_then(generated_name) {
                    Some(name) => break Some(name),
                    None => match retries.next() {
                        Some(delay) => cx.background_executor().timer(delay).await,
                        None => break None,
                    },
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.care.naming.remove(&tab);
                let mut tabs = this.workspaces.iter().flat_map(|w| &w.tabs);
                let as_it_was = tabs.any(|t| {
                    t.id == tab && t.custom_title.is_none() && t.chat_name.as_ref() == Some(&seed)
                });
                if let Some(name) = name.filter(|_| as_it_was) {
                    this.set_chat_name(tab, name);
                    this.remember();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
