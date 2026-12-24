// The sound, its volume and the test of the notifications follow Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/renderer/src/components/settings/notifications/NotificationsPane.tsx
//   src/renderer/src/components/settings/notifications/NotificationSoundSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows of the notifications that are more than a switch.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::*;

use super::super::Workbench;
use super::segments_of;
use crate::config::Config;
use crate::i18n::tr;
use crate::sounds;

const VOLUME: &str = "notifications.sound_volume";
const VOLUMES: &[(u8, &str)] = &[(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")];

impl Workbench {
    pub(super) fn sound_control(config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let chosen = sounds::chosen(&config.notifications).to_owned();
        let name = sounds::CHOICES
            .iter()
            .find(|(id, _)| *id == chosen)
            .map_or("System Default", |(_, name)| *name);
        let button = Button::new("notification-sound")
            .debug_selector(|| "notification-sound".to_owned())
            .outline()
            .small()
            .label(tr(name))
            .dropdown_caret(true);
        if fixed {
            return div().child(button);
        }
        let workbench = cx.weak_entity();
        div().child(button.dropdown_menu(move |menu, _, _| {
            sounds::CHOICES.iter().fold(menu, |menu, &(id, name)| {
                let workbench = workbench.clone();
                let item = PopupMenuItem::new(tr(name)).checked(id == chosen);
                menu.item(item.on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| {
                        this.change_setting("notifications.sound_id", Some(id), window, cx);
                    });
                }))
            })
        }))
    }

    pub(super) fn volume_control(config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let volume = config.notifications.sound_volume;
        if fixed {
            return div().child(format!("{volume}%"));
        }
        segments_of(VOLUMES, volume, cx, |this, volume, window, cx| {
            let volume = i64::from(volume);
            this.put_setting(VOLUME, Some(volume.into()), window, cx);
        })
    }

    pub(super) fn test_control(cx: &Context<Self>) -> Div {
        div().child(
            Button::new("notification-test")
                .debug_selector(|| "notification-test".to_owned())
                .outline()
                .small()
                .label(tr("Send test notification"))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.send_test_notification(window, cx);
                })),
        )
    }
}
