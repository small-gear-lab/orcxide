//! What is written in the message boxes of the chats and not sent, which is kept over a restart, as Orca keeps it.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{App, Context, Window};

use super::composer::Composer;
use super::{Id, Workbench};
use crate::layout::Node;
use crate::saved::{Draft, SavedTab};

/// How long after the last change the layout is written.
const SETTLE: Duration = Duration::from_millis(500);

impl Workbench {
    /// Note what the boxes of the open chats hold, and have the layout written where that changed.
    pub(super) fn keep_message_drafts(&mut self, cx: &Context<Self>) {
        let mut changed = false;
        for chat in self.chat.iter().chain(&self.care.beside) {
            let draft = Draft {
                text: chat.composer.input.read(cx).value().to_string(),
                attached: chat.composer.attached.clone(),
            };
            let kept = self.sidebar.drafts.get(&chat.pane);
            if draft.text.trim().is_empty() && draft.attached.is_empty() {
                changed |= self.sidebar.drafts.remove(&chat.pane).is_some();
            } else if kept != Some(&draft) {
                self.sidebar.drafts.insert(chat.pane, draft);
                changed = true;
            }
        }
        if changed {
            self.sidebar.draft_save = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SETTLE).await;
                let _ = this.update(cx, |this, _| this.remember());
            }));
        }
    }

    /// The drafts of the panes of `layout`, by their sessions.
    pub(super) fn message_drafts_to_save(&self, layout: &Node) -> Vec<(Id, Draft)> {
        let panes = layout.panes().into_iter();
        panes
            .filter_map(|pane| {
                let session = self.panes.get(&pane)?.session?;
                // What no chat was opened for yet waits to be given to it.
                let draft = self.sidebar.drafts.get(&pane).cloned().or_else(|| {
                    self.sidebar.unsent.get(&pane).map(|text| Draft {
                        text: text.clone(),
                        attached: Vec::new(),
                    })
                })?;
                Some((session, draft))
            })
            .collect()
    }

    /// Give the drafts back to their panes. Where a new process stands in the place of the one that is gone, the draft
    /// is still the user's, and is not sent.
    pub(super) fn restore_message_drafts(&mut self, saved: &SavedTab, panes: &HashMap<Id, Id>) {
        for (session, draft) in &saved.drafts {
            if let Some(&pane) = panes.get(session) {
                self.sidebar.drafts.insert(pane, draft.clone());
            }
        }
    }

    /// Put the draft of a pane into the box of the chat that is opened for it.
    pub(super) fn give_message_draft(
        &self,
        pane: Id,
        composer: &mut Composer,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(draft) = self.sidebar.drafts.get(&pane) {
            composer.attached.clone_from(&draft.attached);
            composer.input.update(cx, |input, cx| {
                input.set_value(draft.text.clone(), window, cx);
            });
        }
    }
}
