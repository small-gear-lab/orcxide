// The menu of how a chat looks, at the top of the chat, follows Orca (https://github.com/stablyai/orca), commit
// ff0a65441:
//   src/renderer/src/components/native-chat/appearance/NativeChatSettingsButton.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The size of the text of the chat and its width, changed where the chat is.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::*;

use crate::config::{CHAT_TEXT_SIZES, ChatConfig, ChatWidth};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;

const WIDTHS: [(&str, &str, ChatWidth); 3] = [
    ("comfortable", "Comfortable", ChatWidth::Comfortable),
    ("wide", "Wide", ChatWidth::Wide),
    ("full", "Full", ChatWidth::Full),
];

impl Workbench {
    /// Make the text of the chat `step` pixels larger, or give it its own size again.
    pub(in crate::workbench) fn step_chat_text(
        &mut self,
        step: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = step.map(|step| {
            let (least, most) = CHAT_TEXT_SIZES;
            f64::from((self.prefs.chat.text_size + step).clamp(least, most)).into()
        });
        self.write_setting("chat.text_size", size, window, cx);
    }

    pub(super) fn chat_appearance_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let chat = &self.prefs.chat;
        let (size, width, matching) = (chat.text_size, chat.width, chat.match_terminal);
        let usual = ChatConfig::default().text_size;
        let workbench = cx.weak_entity();
        Button::new("chat-appearance")
            .debug_selector(|| "chat-appearance".to_owned())
            .ghost()
            .xsmall()
            .icon(IconName::Settings)
            .tooltip(tr("Chat settings"))
            .dropdown_menu(move |mut menu, _, _| {
                let title = trf("Text size: {} px", &[&size.to_string()]);
                menu = menu.item(PopupMenuItem::new(title).disabled(true));
                let (least, most) = CHAT_TEXT_SIZES;
                for (name, step, off) in [
                    ("Increase font size", Some(1.), size >= most),
                    ("Decrease font size", Some(-1.), size <= least),
                    ("Reset", None, (size - usual).abs() < f32::EPSILON),
                ] {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(tr(name)).disabled(matching || off);
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.step_chat_text(step, window, cx);
                        });
                    }));
                }
                if matching {
                    let hint = PopupMenuItem::new(tr("Set by terminal interface."));
                    menu = menu.item(hint.disabled(true));
                }
                menu = menu.separator();
                menu = menu.item(PopupMenuItem::new(tr("Width")).disabled(true));
                for (value, name, of) in WIDTHS {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(tr(name)).checked(width == of);
                    menu = menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.change_setting("chat.width", Some(value), window, cx);
                        });
                    }));
                }
                menu
            })
    }
}
