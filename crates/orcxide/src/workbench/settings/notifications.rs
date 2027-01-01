// The sound, its volume and the test of the notifications follow Orca (https://github.com/stablyai/orca), commit
// f1b336028:
//   src/renderer/src/components/settings/notifications/NotificationsPane.tsx
//   src/renderer/src/components/settings/notifications/NotificationSoundSection.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows of the notifications that are more than a switch.

use std::path::Path;
use std::process::Stdio;
use std::thread;

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;

use super::super::Workbench;
use crate::config::Config;
use crate::i18n::tr;
use crate::sounds;

const SOUND: &str = "notifications.sound_id";
const VOLUME: &str = "notifications.sound_volume";

/// The slider of the volume, while the settings are shown.
pub(super) type Volume = (Entity<SliderState>, Subscription);

impl Workbench {
    pub(super) fn sound_control(config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let chosen = sounds::chosen(&config.notifications).to_owned();
        let own = config.notifications.sound.clone();
        let own_name = own.as_deref().map(|file| {
            file.file_name()
                .map_or(file.as_os_str(), |name| name)
                .to_string_lossy()
                .into_owned()
        });
        let name = sounds::CHOICES
            .iter()
            .find(|(id, _)| *id == chosen)
            .map_or("System Default", |(_, name)| *name);
        let label = match (&own_name, chosen.as_str()) {
            (Some(own), "custom") => own.clone().into(),
            _ => SharedString::from(tr(name)),
        };
        let button = Button::new("notification-sound")
            .debug_selector(|| "notification-sound".to_owned())
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .disabled(!config.notifications.enabled);
        let column = div().flex().flex_col().items_end().gap_1();
        let column = if fixed {
            column.child(button)
        } else {
            let workbench = cx.weak_entity();
            column.child(button.dropdown_menu(move |menu, _, _| {
                let choices = sounds::CHOICES
                    .iter()
                    .filter(|(id, _)| *id != "custom")
                    .map(|&(id, name)| (id, SharedString::from(tr(name))))
                    .chain(own_name.iter().map(|own| ("custom", own.clone().into())));
                let menu = choices.fold(menu, |menu, (id, name)| {
                    let workbench = workbench.clone();
                    let item = PopupMenuItem::new(name).checked(id == chosen);
                    menu.item(item.on_click(move |_, window, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.pick_choice(id, window, cx);
                        });
                    }))
                });
                let workbench = workbench.clone();
                let pick = if own_name.is_some() {
                    "Change custom file"
                } else {
                    "Choose custom file"
                };
                menu.separator().item(PopupMenuItem::new(tr(pick)).on_click(
                    move |_, window, cx| {
                        let _ = workbench.update(cx, |_, cx| Self::pick_sound(window, cx));
                    },
                ))
            }))
        };
        column.children(own.map(|file| {
            div()
                .max_w(px(320.0))
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{} {}", tr("Custom:"), file.display()))
        }))
    }

    /// Take the sound `id`, and let it be heard.
    pub(super) fn pick_choice(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_setting(SOUND, Some(id), window, cx);
        self.preview_sound(cx);
    }

    fn pick_sound(window: &Window, cx: &Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.take_sound_file(&path, window, cx);
            });
        })
        .detach();
    }

    fn take_sound_file(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = file.to_string_lossy().into_owned();
        self.put_setting("notifications.sound", Some(text.into()), window, cx);
        self.pick_choice("custom", window, cx);
    }

    /// Play the chosen sound, and say when that cannot be done.
    fn preview_sound(&self, cx: &Context<Self>) {
        if matches!(sounds::chosen(&self.notifications), "system" | "none") {
            return;
        }
        let command = match self.sound_command() {
            Ok(Some((command, sound))) if sound.is_file() => Some(command),
            _ => None,
        };
        let (done, played) = async_channel::bounded(1);
        // A thread of its own: it waits for as long as the sound plays.
        thread::spawn(move || {
            let played = command.is_some_and(|mut command| {
                command
                    .stdin(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            });
            let _ = done.send_blocking(played);
        });
        cx.spawn(async move |this, cx| {
            if played.recv().await == Ok(false) {
                let _ = this.update(cx, |this, cx| {
                    this.settings.said = Some(tr("Notification sound could not be played").into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The slider of the volume, which writes the setting once it is let go.
    pub(super) fn volume_field(&self, window: &Window, cx: &mut Context<Self>) -> Volume {
        let volume = f32::from(self.notifications.sound_volume.min(100));
        let state = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(5.0)
                .default_value(volume)
        });
        let moved = cx.subscribe_in(&state, window, |this, _, event, window, cx| match event {
            SliderEvent::Change(_) => cx.notify(),
            SliderEvent::Release(value) => {
                #[expect(clippy::cast_possible_truncation, reason = "from 0 to 100")]
                let volume = value.end().round() as i64;
                this.put_setting(VOLUME, Some(volume.into()), window, cx);
            }
        });
        (state, moved)
    }

    /// Show the volume the settings file holds now.
    pub(super) fn refresh_volume(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((state, _)) = &self.settings.volume {
            let volume = f32::from(self.notifications.sound_volume.min(100));
            state.update(cx, |state, cx| state.set_value(volume, window, cx));
        }
    }

    pub(super) fn volume_control(&self, config: &Config, fixed: bool, cx: &Context<Self>) -> Div {
        let slider = self.settings.volume.as_ref().map(|(state, _)| state);
        #[expect(clippy::cast_possible_truncation, reason = "from 0 to 100")]
        let volume = slider.map_or_else(
            || i64::from(config.notifications.sound_volume),
            |state| state.read(cx).value().end().round() as i64,
        );
        div()
            .flex()
            .items_center()
            .gap_3()
            .children(slider.map(|state| {
                div()
                    .w(px(200.0))
                    .child(Slider::new(state).disabled(fixed || !config.notifications.enabled))
            }))
            .child(format!("{volume}%"))
    }

    pub(super) fn test_control(&self, cx: &Context<Self>) -> Div {
        let tested = self.attention.tested.map(|(said, hint)| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(said))
                .children(hint.map(|hint| div().child(tr(hint))))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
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
            .children(tested)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::TestAppContext;

    use crate::workbench::tests::workbench;
    use crate::workbench::{SettingsFiles, ShowSettings};

    /// Wait until `done`, which other threads bring about.
    fn wait(
        cx: &mut gpui_kit::VisualTestContext,
        mut done: impl FnMut(&mut gpui_kit::VisualTestContext) -> bool,
    ) {
        let until = Instant::now() + Duration::from_secs(10);
        while !done(cx) {
            assert!(Instant::now() < until, "nothing came");
            std::thread::sleep(Duration::from_millis(10));
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn a_chosen_sound_is_heard_and_a_failure_is_said(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let root =
            std::env::temp_dir().join(format!("orcxide-sound-preview-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let heard = root.join("heard");
        let player = root.join("play");
        // It fails for a file that is named so.
        let script = format!(
            "#!/bin/sh\necho \"$1 ${{2##*/}}\" >> '{}'\ncase \"$2\" in *broken*) exit 1;; esac\n",
            heard.display()
        );
        crate::stand_in::write(&player, &script);
        let broken = root.join("broken.ogg");
        std::fs::write(&broken, "not a sound").expect("file");
        let (view, cx) = workbench(cx);
        let files = SettingsFiles {
            user: root.join("config.toml"),
            managed: root.join("managed.toml"),
        };
        let user = files.user.clone();
        cx.update(|_, cx| {
            view.update(cx, |this, _| {
                this.programs.play = player.clone();
                this.set_settings_files(Some(files));
            });
        });
        cx.dispatch_action(ShowSettings);
        cx.run_until_parked();
        let lines = || std::fs::read_to_string(&heard).unwrap_or_default();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.pick_choice("bong", window, cx));
        });
        wait(cx, |_| lines() == "--volume=1 bong.mp3\n");
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.take_sound_file(&broken, window, cx));
        });
        wait(cx, |cx| {
            cx.update(|_, cx| view.read(cx).settings.said.is_some())
        });
        assert!(lines().ends_with("--volume=1 broken.ogg\n"));
        let written = std::fs::read_to_string(&user).expect("settings");
        assert!(written.contains("sound_id = \"custom\""), "{written}");
        // The desktop's own sound is not played here, and the file is kept.
        cx.update(|window, cx| {
            view.update(cx, |this, cx| this.pick_choice("system", window, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let chosen = view.read(cx);
            assert_eq!(crate::sounds::chosen(&chosen.notifications), "system");
            assert!(chosen.notifications.sound.is_some());
        });
        assert_eq!(lines().lines().count(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
