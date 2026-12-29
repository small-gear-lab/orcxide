// The offer in the status bar to resume the chats that a restart cut off is ported from Orca
// (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/renderer/src/components/status-bar/attention/StatusBarAttentionPill.tsx
//   src/renderer/src/components/native-chat-recovery/toast/NativeChatResumeToast.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agents whose turns a restart cut off, when "Resume running agents on restart" is off: the status bar says how
//! many they are, lists them, and asks them to carry on when told.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::restore::CARRY_ON;
use crate::i18n::{tr, trf};
use crate::layout::Id;

impl Workbench {
    /// The tabs that wait to be resumed, each with the name it is listed by.
    fn to_resume(&self) -> Vec<(Id, String)> {
        let tabs = self.workspaces.iter().flat_map(|workspace| {
            let place = workspace.path.as_deref().map(|path| self.labels_of(path).1);
            let tabs = workspace.tabs.iter().filter(|tab| tab.to_resume);
            tabs.map(move |tab| {
                let name = tab.custom_title.as_ref().or(tab.name.as_ref());
                let name = name.map_or_default(String::clone);
                let name = place
                    .as_ref()
                    .map_or_else(|| name.clone(), |place| format!("{name} — {place}"));
                (tab.id, name)
            })
        });
        tabs.collect()
    }

    /// Ask every agent that waits to carry on; one that does not read yet goes on waiting.
    fn resume_cut_off(&mut self, cx: &mut Context<Self>) {
        let reader = self.reader(None);
        for workspace in &mut self.workspaces {
            for tab in workspace.tabs.iter_mut().filter(|tab| tab.to_resume) {
                // The pane of the agent that the tab is for.
                let pane = tab.layout.panes().into_iter().find(|pane| {
                    let file = self.panes.get(pane).and_then(|p| p.status_file.as_ref());
                    file.is_some() && file == tab.status_file.as_ref()
                });
                let pane = pane.unwrap_or(tab.active);
                if let Some(pane) = self.panes.get(&pane)
                    && pane.view.read(cx).say(&reader, CARRY_ON)
                {
                    tab.to_resume = false;
                }
            }
        }
        self.remember();
        cx.notify();
    }

    fn dismiss_cut_off(&mut self, cx: &mut Context<Self>) {
        for tab in self.workspaces.iter_mut().flat_map(|w| &mut w.tabs) {
            tab.to_resume = false;
        }
        self.remember();
        cx.notify();
    }

    fn show_cut_off(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.workspaces.iter().find_map(|workspace| {
            let at = workspace.tabs.iter().position(|tab| tab.id == id)?;
            Some((workspace.path.clone(), at))
        });
        if let Some((path, at)) = found {
            self.show_workspace(path, window, cx);
            self.show_tab(at, window, cx);
            cx.notify();
        }
    }

    pub(super) fn resume_offer_segment(
        &self,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let waiting = self.to_resume();
        let count = waiting.len();
        if count == 0 {
            return None;
        }
        let label = if count == 1 {
            trf("{} agent to resume", &["1"])
        } else {
            trf("{} agents to resume", &[&count.to_string()])
        };
        let workbench = cx.weak_entity();
        let button = Button::new("status-resume")
            .debug_selector(|| "status-resume".to_owned())
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::Play))
            .label(label)
            .dropdown_menu(move |menu, _, _| {
                let acts =
                    |label: SharedString, act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                        let workbench = workbench.clone();
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| act(this, window, cx));
                        })
                    };
                let menu = waiting.iter().fold(menu, |menu, (id, name)| {
                    let (workbench, id) = (workbench.clone(), *id);
                    menu.item(
                        PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                            let _ =
                                workbench.update(cx, |this, cx| this.show_cut_off(id, window, cx));
                        }),
                    )
                });
                menu.separator()
                    .item(acts(tr("Resume").into(), |this, _, cx| {
                        this.resume_cut_off(cx);
                    }))
                    .item(acts(tr("Dismiss all").into(), |this, _, cx| {
                        this.dismiss_cut_off(cx);
                    }))
            });
        Some(button)
    }
}
