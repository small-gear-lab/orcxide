// Following the end of the conversation until the reader goes up, and the button back to it, follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/native-chat/viewport/scroll/native-chat-autoscroll.ts
//   src/renderer/src/components/native-chat/viewport/scroll/NativeChatJumpToLatest.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The place of the reader: at the end, which is kept in sight, or further up, which is left as it is.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use crate::i18n::tr;
use crate::workbench::Workbench;

/// How far from the end the way back is not offered yet.
const NEARBY: Pixels = px(48.);
/// How near the end a reader who scrolls down is followed again.
const ARRIVED: Pixels = px(4.);

/// How much of the conversation is below what is seen.
pub(super) fn below(scroll: &ScrollHandle) -> Pixels {
    (scroll.max_offset().y + scroll.offset().y).max(px(0.))
}

impl Workbench {
    /// How far the end of the chat is below what is seen.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_below(&self) -> Option<Pixels> {
        Some(below(&self.chat.as_ref()?.scroll))
    }

    /// Read the chat again as that of an agent in `directory`.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_from(
        &mut self,
        directory: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = &mut self.chat {
            chat.composer = crate::workbench::composer::Composer::new(Some(directory), window, cx);
            chat.composer
                .check_spelling(self.prefs.chat.composer_spellcheck, cx);
            chat.read = None;
        }
        self.read_chat(window, cx);
    }

    /// The zoom of the enlarged picture, against its fitted size; absent while fitted.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_picture_zoom(&self) -> Option<f32> {
        self.chat.as_ref()?.picture_zoom()
    }

    #[cfg(test)]
    pub(in crate::workbench) fn chat_enlarged(&self) -> Option<(usize, usize)> {
        self.chat.as_ref()?.enlarged
    }

    #[cfg(test)]
    pub(in crate::workbench) fn chat_linked(&self, index: usize) -> Option<String> {
        self.chat.as_ref()?.linked.get(index)?.clone()
    }

    /// The words of the message in the row at the top of the view.
    #[cfg(test)]
    pub(in crate::workbench) fn chat_top_message(&self) -> Option<String> {
        let chat = self.chat.as_ref()?;
        let top = chat.scroll.top_item();
        let working = Self::works(chat);
        let folded = chat.folds().hidden;
        let message = (0..chat.messages.len()).find(|&at| {
            !folded.contains(&at)
                && super::runs::row_of(&chat.messages, working, &folded, at) == top
        })?;
        Some(chat.messages[message].text.clone())
    }

    /// Keep the end of the chat in sight from now on.
    pub(in crate::workbench) const fn follow_chat(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.following = true;
        }
    }

    pub(super) fn chat_wheeled(
        &mut self,
        event: &ScrollEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event.delta.pixel_delta(window.line_height()).y;
        let Some(chat) = &mut self.chat else {
            return;
        };
        // The mark of what was gone to stays until the reader moves.
        chat.rail.picked = None;
        // The button over a selection would stay where the text was.
        chat.selected = None;
        if delta > px(0.) {
            if chat.scroll.max_offset().y > px(0.) {
                chat.following = false;
                cx.notify();
            }
        } else if delta < px(0.) && !chat.following {
            // Where the wheel took the view is known once every listener has had it.
            let pane = chat.pane;
            cx.defer_in(window, move |this, _, cx| {
                if let Some(chat) = this.chat_mut(pane)
                    && below(&chat.scroll) <= ARRIVED
                {
                    chat.following = true;
                }
                cx.notify();
            });
        }
    }

    /// A file that a message links to is opened in the editor, and an address as one of a terminal is.
    pub(super) fn link_opener(cx: &Context<Self>) -> super::rows::LinkOpener {
        let workbench = cx.weak_entity();
        Box::new(move |address, click, window, cx| {
            let shift = click.modifiers().shift;
            let address = address.to_owned();
            let _ = workbench.update(cx, |this, cx| {
                let directory = this
                    .chat
                    .as_ref()
                    .and_then(|chat| chat.composer.directory());
                let of_host = this.chat.as_ref().is_some_and(|c| c.host.is_some());
                if of_host && (address.starts_with("file://") || !address.contains("://")) {
                    this.open_link_on_host(&address, window, cx);
                    return;
                }
                if let Some(number) = item_link(&address) {
                    this.open_linked_item(number, window, cx);
                    return;
                }
                match super::paths::followed(&address, directory) {
                    Some(file) => {
                        this.view_file_at(&file.path, file.line, file.column, window, cx);
                    }
                    None if address.contains("://") => {
                        this.open_terminal_link(address, shift, window, cx);
                    }
                    None => {}
                }
            });
        })
    }

    /// A file of a host that a message links to is shown among the files of its workspace.
    pub(super) fn open_link_on_host(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = &self.chat else {
            return;
        };
        let directory = chat
            .host
            .as_ref()
            .and_then(|h| h.files.directory.as_deref());
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let place = tabs
            .filter(|tab| tab.layout.panes().contains(&chat.pane))
            .find_map(|tab| tab.host.as_ref());
        let Some(file) = super::paths::named(address, directory) else {
            return;
        };
        let Some((host, root)) = place.and_then(|p| Some((p.host.clone(), p.directory.clone()?)))
        else {
            return;
        };
        let within = file.path.strip_prefix(&root).ok().and_then(|p| p.to_str());
        if let Some(within) = within.map(str::to_owned) {
            let at = file.line.map(|line| (line, file.column.unwrap_or(1)));
            self.open_host_file((host, root), within, at, window, cx);
        }
    }

    /// The conversation, with the way back to its end over it.
    pub(super) fn messages_area(
        &self,
        chat: &super::Chat,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let pane = chat.pane;
        let away = !chat.following && below(&chat.scroll) > NEARBY;
        let jump = away.then(|| {
            let button = Button::new("jump-latest")
                .debug_selector(|| "jump-latest".to_owned())
                .outline()
                .small()
                .rounded_full()
                .icon(IconName::ArrowDown)
                .tooltip(tr("Jump to latest"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.follow_chat();
                    cx.notify();
                }));
            div()
                .absolute()
                .bottom_3()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(div().rounded_full().bg(cx.theme().popover).child(button))
        });
        div()
            .id(("messages-area", pane))
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_mouse_up(MouseButton::Left, cx.listener(Self::selected_in_chat))
            .child(self.messages_view(chat, cx))
            .child(Self::rail_room(chat))
            .children(self.prompt_rail(chat, cx))
            .children(jump)
            .children(Self::selection_button(chat, cx))
    }
}

/// The number of the item that `[words](item:<n>)` links.
// As Orca's item links (`src/shared/agent-session/agent-session-attachments.ts` of
// https://github.com/stablyai/orca at commit ff0a65441). Copyright (c) 2026 Lovecast Inc., MIT License: see
// licenses/orca-MIT.txt.
fn item_link(address: &str) -> Option<u64> {
    address.strip_prefix("item:")?.parse().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_link_to_an_item_names_its_number() {
        assert_eq!(super::item_link("item:12"), Some(12));
        assert_eq!(super::item_link("item:x"), None);
        assert_eq!(super::item_link("items.md"), None);
    }
}
