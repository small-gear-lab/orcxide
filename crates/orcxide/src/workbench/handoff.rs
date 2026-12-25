// "Hand off to agent" and what its dialog offers and says follow Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/renderer/src/components/terminal-pane/session-continuation/terminal-agent-session-continuation.ts
//   src/renderer/src/components/agent-session-continuation/AgentSessionContinuationDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Going on with a conversation in a new one of another agent, or the same. The old one is only read.

use std::fs;
use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{AGENTS, Handoff, Message, Roots, Session, conversation, session_file_of};

use super::dialog::button;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};
use crate::launch::Launch;
use crate::layout::Id;
use crate::status::session_file;

/// The dialog, while it is open.
pub(super) struct Handing {
    source: Handoff,
    /// The key of the agent that is chosen.
    agent: String,
    full: bool,
    focus: FocusHandle,
}

/// What is read of the source before it is offered.
struct Reading {
    source: Handoff,
    kind: String,
    id: Option<String>,
    roots: Vec<Roots>,
}

impl Reading {
    /// Find the file of the conversation, and the last that was said in it.
    fn read(self) -> Handoff {
        let Self {
            mut source,
            kind,
            id,
            roots,
        } = self;
        source.transcript = source.transcript.filter(|file| file.is_file()).or_else(|| {
            let id = id?;
            roots
                .iter()
                .find_map(|roots| session_file_of(roots, &kind, &id))
        });
        if let Some(file) = &source.transcript {
            let said = conversation(&kind, file);
            let last = |from_user: bool| {
                let spoken = |m: &&Message| m.from_user == from_user && !m.tool;
                said.iter().rev().find(spoken).map(|m| m.text.clone())
            };
            source.last_prompt = last(true);
            source.last_answer = last(false);
        }
        source
    }
}

/// The name of the agent with this key, as the catalog has it.
fn named(key: &str) -> &str {
    let id = key.split(':').next().unwrap_or(key);
    AGENTS
        .iter()
        .find(|agent| agent.id == id)
        .map_or(key, |agent| agent.name)
}

impl Workbench {
    /// The agents a conversation can be handed to.
    fn hand_off_agents(&self) -> Vec<Launch> {
        let launches = self.launches().into_iter();
        launches
            .filter(|launch| launch.id.is_some() && launch.host.is_none())
            .collect()
    }

    /// Hand off the conversation of the agent in this pane.
    pub(super) fn hand_off_pane(&self, pane: Id, window: &Window, cx: &Context<Self>) {
        let tabs = &self.workspace().tabs;
        let Some(tab) = tabs.iter().find(|tab| tab.layout.panes().contains(&pane)) else {
            return;
        };
        let Some(held) = self.panes.get(&pane) else {
            return;
        };
        let file = held.status_file.clone().or_else(|| tab.status_file.clone());
        let read = |path: PathBuf| {
            let text = fs::read_to_string(path).ok()?;
            Some(text.trim().to_owned()).filter(|text| !text.is_empty())
        };
        let view = held.view.read(cx);
        let source = Handoff {
            agent: tab.agent.clone(),
            title: tab.custom_title.clone().or_else(|| tab.name.clone()),
            directory: view.working_directory(),
            transcript: file
                .as_ref()
                .and_then(|file| read(file.with_extension("transcript")))
                .map(PathBuf::from),
            captured: view.retained_text(),
            ..Handoff::default()
        };
        let id = file.and_then(|file| read(session_file(&file)));
        self.read_hand_off(source, id, window, cx);
    }

    /// Hand off a past conversation.
    pub(super) fn hand_off_session(
        &self,
        account: Option<&str>,
        session: &Session,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let agent = account.map_or_else(
            || session.agent.to_owned(),
            |account| format!("{}:{account}", session.agent),
        );
        let source = Handoff {
            agent: Some(agent),
            title: Some(session.title.clone()),
            directory: session.directory.clone(),
            captured: session.preview.clone(),
            ..Handoff::default()
        };
        self.read_hand_off(source, Some(session.id.clone()), window, cx);
    }

    fn read_hand_off(
        &self,
        source: Handoff,
        id: Option<String>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let key = source.agent.clone().unwrap_or_default();
        let (kind, account) = key
            .split_once(':')
            .map_or((key.as_str(), None), |(kind, name)| (kind, Some(name)));
        let roots = self
            .session_places()
            .into_iter()
            .filter(|(name, _)| name.as_deref() == account)
            .map(|(_, roots)| roots)
            .collect();
        let reading = Reading {
            kind: kind.to_owned(),
            source,
            id,
            roots,
        };
        let read = cx.background_spawn(async move { reading.read() });
        cx.spawn_in(window, async move |this, cx| {
            let source = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.offer_hand_off(source, window, cx);
            });
        })
        .detach();
    }

    fn offer_hand_off(&mut self, source: Handoff, window: &mut Window, cx: &mut Context<Self>) {
        let agents = self.hand_off_agents();
        let has = |key: &str| agents.iter().any(|l| l.key.as_deref() == Some(key));
        let chosen = source
            .agent
            .clone()
            .filter(|key| has(key))
            .or_else(|| Some(self.agents.default.clone()).filter(|key| has(key)))
            .or_else(|| agents.first().and_then(|l| l.key.clone()));
        let said = if source.prompt(false).is_none() {
            Some("No session context is available to continue in a new session.")
        } else {
            chosen
                .is_none()
                .then_some("No enabled agents were detected on this workspace host.")
        };
        if let Some(said) = said {
            self.sidebar.report(tr(said).to_owned());
        } else if let Some(agent) = chosen {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            self.handing = Some(Box::new(Handing {
                source,
                agent,
                full: false,
                focus,
            }));
        }
        cx.notify();
    }

    /// Give the keys to the dialog, when it is open.
    pub(super) fn focus_hand_off(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(handing) = &self.handing else {
            return false;
        };
        handing.focus.focus(window, cx);
        true
    }

    fn close_hand_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.handing = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Start the chosen agent on the conversation. Claude Code is given it unsent, as in Orca.
    fn start_hand_off(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handing) = self.handing.take() else {
            return;
        };
        let found = self
            .hand_off_agents()
            .into_iter()
            .find(|l| l.key.as_ref() == Some(&handing.agent));
        let (Some(mut launch), Some(prompt)) = (found, handing.source.prompt(handing.full)) else {
            return self.close_hand_off(window, cx);
        };
        if let Some(directory) = handing.source.directory.filter(|d| d.is_dir()) {
            self.show_holder(&directory, window, cx);
            launch.directory = Some(directory);
        }
        let drafted = launch.id == Some("claude");
        if !drafted {
            launch.prompt = Some(prompt.clone());
        }
        self.start_agent(launch, window, cx);
        if drafted {
            let chat = self
                .chat
                .as_ref()
                .filter(|_| self.overlay == Some(Overlay::Chat));
            if let Some(chat) = chat {
                let input = chat.composer.input.clone();
                input.update(cx, |input, cx| input.set_value(prompt, window, cx));
            } else {
                self.draft_when_ready(prompt, window, cx);
            }
        }
        cx.notify();
    }

    /// The content of the dialog.
    pub(super) fn hand_off_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let handing = self.handing.as_ref()?;
        let theme = cx.theme();
        let source = &handing.source;
        let session = source
            .title
            .clone()
            .unwrap_or_else(|| tr("Current session").to_owned());
        let about = source.agent.as_deref().map_or_else(
            || trf("{} · original stays unchanged", &[&session]),
            |agent| {
                trf(
                    "From {} · {} · original stays unchanged",
                    &[named(agent), &session],
                )
            },
        );
        let muted = theme.muted_foreground;
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        let chip = |id: ElementId, label: SharedString, on: bool| {
            div()
                .id(id)
                .px_2()
                .rounded_md()
                .border_1()
                .cursor_pointer()
                .border_color(theme.border)
                .when(on, |chip| chip.bg(theme.secondary))
                .child(label)
        };
        let agents = self.hand_off_agents().into_iter().filter_map(|launch| {
            let key = launch.key?;
            let on = key == handing.agent;
            let selector = format!("hand-off-{key}");
            Some(
                chip(
                    ElementId::Name(selector.clone().into()),
                    launch.name.into(),
                    on,
                )
                .debug_selector(move || selector)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(handing) = &mut this.handing {
                        handing.agent.clone_from(&key);
                        cx.notify();
                    }
                })),
            )
        });
        let mut contexts = vec![(false, "Latest status (recommended)")];
        if source.has_transcript() {
            contexts.push((true, "Full transcript"));
        }
        let contexts = contexts.into_iter().map(|(full, label)| {
            let id = if full {
                "hand-off-full"
            } else {
                "hand-off-latest"
            };
            chip(id.into(), tr(label).into(), handing.full == full)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(handing) = &mut this.handing {
                        handing.full = full;
                        cx.notify();
                    }
                }))
        });
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .track_focus(&handing.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_hand_off(window, cx);
                }
            }))
            .child(div().text_color(muted).child(about))
            .child(heading("Agent"))
            .child(div().flex().flex_wrap().gap_1().children(agents))
            .child(heading("Context"))
            .child(div().flex().flex_wrap().gap_1().children(contexts))
            .children(handing.full.then(|| {
                div()
                    .text_color(muted)
                    .child(tr("Slower, and uses more of your plan or API credits."))
            }))
            .child(Self::hand_off_buttons(cx));
        Some(content.into_any_element())
    }

    fn hand_off_buttons(cx: &Context<Self>) -> Div {
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("hand-off-cancel", tr("Cancel"), false, cx)
                    .debug_selector(|| "hand-off-cancel".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.close_hand_off(window, cx))),
            )
            .child(
                button("hand-off-start", tr("Start session"), true, cx)
                    .debug_selector(|| "hand-off-start".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.start_hand_off(window, cx))),
            )
    }
}
