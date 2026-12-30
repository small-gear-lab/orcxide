// The key and its words follow Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/rail-page/rail-page-search-shortcut.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Search this page": the key that puts the cursor in the search field of Tasks, Skills, Artifacts, Automations or
//! Activity.

use gpui_kit::*;

use super::keybound::SearchPage;
use super::{Overlay, Workbench};

/// The key context of a page that has a search field.
pub(super) const CONTEXT: &str = "RailPage";

impl Workbench {
    pub(super) fn searched_page<E: InteractiveElement>(page: E, cx: &Context<Self>) -> E {
        page.key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &SearchPage, window, cx| {
                if let Some(input) = this.page_search() {
                    input.update(cx, |input, cx| input.focus(window, cx));
                }
            }))
    }

    /// The search field of the page that is shown.
    fn page_search(&self) -> Option<Entity<gpui_kit::component::input::InputState>> {
        let field = match self.overlay? {
            Overlay::Skills => &self.skills.search,
            Overlay::Activity => &self.inbox.search,
            Overlay::Artifacts => return self.artifacts_search(),
            Overlay::Automations => return self.automations_search(),
            Overlay::Tasks => return self.tasks_search(),
            _ => return None,
        };
        field.as_ref().map(|(input, _)| input.clone())
    }
}
