// The page of the mobile emulator and its words follow Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/components/settings/mobile/emulator/MobileEmulatorSettingsPane.tsx
//   src/renderer/src/components/settings/mobile/emulator/MobileEmulatorAvailabilityDetails.tsx
//   src/renderer/src/components/settings/mobile/emulator/EmulatorOpeningSettings.tsx
//   src/renderer/src/components/settings/mobile/emulator/MobileEmulatorAgentControlRow.tsx
//   src/shared/emulator/emulator-failure-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Mobile Emulator": whether the Android SDK and a device are there, which device is opened, and what agents do
//! with it. Android only: iOS needs macOS.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;
use serde_json::Value;

use super::super::Workbench;
use super::super::dialog::button;
use crate::cli::emulator::EXAMPLES;
use crate::cli::emulator::android::{Adb, Sdk};
use crate::config::{Config, MobileEmulatorConfig};
use crate::i18n::{tr, trf};

const DEVICE: &str = "mobile_emulator.default_device";
const SDK_PATH: &str = "mobile_emulator.android_sdk_path";

/// What was found of the SDK and of its devices.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::workbench) struct Availability {
    /// The folder of the SDK, or the `adb` of `PATH`.
    pub(in crate::workbench) sdk: Option<PathBuf>,
    /// What [`Adb::devices`] lists, or why it does not.
    pub(in crate::workbench) devices: Result<Vec<Value>, String>,
}

impl Availability {
    fn ready(&self) -> bool {
        self.devices
            .as_ref()
            .is_ok_and(|devices| !devices.is_empty())
    }

    /// The sentence under "Availability".
    fn said(&self) -> String {
        match (&self.sdk, &self.devices) {
            (None, _) => {
                tr("Android SDK not found. Install Android Studio and set ANDROID_HOME.").to_owned()
            }
            (_, Err(why)) => why.clone(),
            (_, Ok(devices)) => match devices.len() {
                0 => {
                    tr("No Android devices or AVDs found. Create one in Android Studio.").to_owned()
                }
                1 => tr("1 emulator device detected.").to_owned(),
                count => trf("{} emulator devices detected.", &[&count.to_string()]),
            },
        }
    }
}

/// Ask the SDK of `settings` what there is.
fn probe(settings: &MobileEmulatorConfig) -> Availability {
    let sdk = Sdk::configured(&settings.android_sdk_path, |name| std::env::var_os(name));
    let Some(sdk) = sdk else {
        return Availability {
            sdk: None,
            devices: Ok(Vec::new()),
        };
    };
    // The folder above `platform-tools`, else `adb` itself.
    let folder = sdk.adb.parent().filter(|at| at.ends_with("platform-tools"));
    let folder = folder.and_then(Path::parent).unwrap_or(&sdk.adb);
    Availability {
        sdk: Some(folder.to_path_buf()),
        devices: Adb { sdk: &sdk }.devices().map_err(|why| why.message),
    }
}

#[derive(Default)]
pub(in crate::workbench) struct Page {
    pub(in crate::workbench) found: Option<Availability>,
    checking: Option<Task<()>>,
}

/// The name of a device of [`Adb::devices`] as the settings keep it: that of a virtual device, which a restart does
/// not change, else the serial.
fn kept_name(device: &Value) -> &str {
    let key = if device["detail"] == "device" {
        "id"
    } else {
        "name"
    };
    device[key].as_str().unwrap_or_default()
}

impl Workbench {
    fn emulator_settings(&self) -> MobileEmulatorConfig {
        let files = self.settings.files.as_ref();
        files
            .and_then(|files| Config::load_from(Some(&files.user), &files.managed).ok())
            .unwrap_or_default()
            .mobile_emulator
    }

    /// Look for the SDK and its devices again. Nothing is asked of `adb`, which starts a server, while it is off.
    pub(super) fn check_emulator(&mut self, cx: &Context<Self>) {
        let settings = self.emulator_settings();
        if !settings.enabled {
            self.settings.emulator = Page::default();
            return;
        }
        let probed = cx
            .background_executor()
            .spawn(async move { probe(&settings) });
        self.settings.emulator.checking = Some(cx.spawn(async move |this, cx| {
            let found = probed.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.emulator.found = Some(found);
                this.settings.emulator.checking = None;
                cx.notify();
            });
        }));
    }

    /// "Default device": the devices there are, and the one that was chosen even if it is gone.
    pub(super) fn emulator_device_control(
        &self,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let chosen = config.mobile_emulator.default_device.clone();
        let found = self.settings.emulator.found.as_ref();
        let devices = found.and_then(|found| found.devices.as_ref().ok());
        let mut choices: Vec<(String, String)> = devices
            .into_iter()
            .flatten()
            .map(|device| {
                let name = device["name"].as_str().unwrap_or_default();
                (kept_name(device).to_owned(), name.to_owned())
            })
            .collect();
        if !chosen.is_empty() && !choices.iter().any(|(kept, _)| *kept == chosen) {
            let gone = format!("{chosen} · {}", tr("Not found"));
            choices.push((chosen.clone(), gone));
        }
        let name = choices
            .iter()
            .find(|(kept, _)| *kept == chosen)
            .map_or_else(|| tr("Choose device").to_owned(), |(_, name)| name.clone());
        let button = Button::new("emulator-device")
            .debug_selector(|| "emulator-device".to_owned())
            .outline()
            .small()
            .label(name)
            .dropdown_caret(true);
        if fixed || !config.mobile_emulator.enabled {
            return div().child(button.disabled(true));
        }
        let workbench = cx.weak_entity();
        div().child(button.dropdown_menu(move |menu, _, _| {
            choices.iter().fold(menu, |menu, (kept, name)| {
                let workbench = workbench.clone();
                let (value, checked) = (kept.clone(), *kept == chosen);
                let item = PopupMenuItem::new(name.clone()).checked(checked);
                menu.item(item.on_click(move |_, window, cx| {
                    let value = value.clone();
                    let _ = workbench.update(cx, |this, cx| {
                        this.put_setting(DEVICE, Some(value.into()), window, cx);
                    });
                }))
            })
        }))
    }

    fn locate_android_sdk(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.first().map(|path| path.display().to_string()) else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.put_setting(SDK_PATH, Some(path.into()), window, cx);
            });
        })
        .detach();
    }

    /// "Availability": the badge, the refresh, and the SDK that was found.
    fn emulator_availability(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let page = &self.settings.emulator;
        let settings = self.emulator_settings();
        let (badge, said) = if !settings.enabled {
            (
                "Disabled",
                tr("Mobile Emulator is disabled in Settings.").to_owned(),
            )
        } else if let Some(found) = &page.found {
            let badge = if found.ready() {
                "Ready"
            } else {
                "Needs setup"
            };
            (badge, found.said())
        } else {
            (
                "Checking...",
                tr("Checking Android SDK support.").to_owned(),
            )
        };
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Availability")),
                    )
                    .child(div().text_color(muted).child(said)),
            )
            .child(
                div()
                    .debug_selector(move || format!("emulator-badge-{badge}"))
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .px_2()
                    .text_xs()
                    .child(tr(badge)),
            )
            .child(
                button(
                    "emulator-refresh",
                    tr("Refresh emulator availability"),
                    false,
                    cx,
                )
                .text_xs()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.check_emulator(cx);
                    cx.notify();
                })),
            );
        let found = page.found.as_ref().filter(|_| settings.enabled);
        let chosen = !settings.android_sdk_path.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(head)
            .children(found.map(|found| Self::emulator_sdk(found, chosen, cx)))
    }

    /// The SDK that was found, and where another is chosen; `chosen` when its folder was set.
    fn emulator_sdk(found: &Availability, chosen: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let detail = found.sdk.as_ref().map_or_else(
            || tr("Not found. Install Android Studio, then create a Virtual Device.").to_owned(),
            |at| {
                let how = if chosen {
                    "Using configured path"
                } else {
                    "Detected at"
                };
                format!("{} {}", tr(how), at.display())
            },
        );
        let download = found.sdk.is_none().then(|| {
            button("android-studio", tr("Download Android Studio"), false, cx)
                .text_xs()
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.open_url("https://developer.android.com/studio");
                }))
        });
        let locate = button("android-sdk-locate", tr("Locate SDK folder"), false, cx)
            .text_xs()
            .on_click(cx.listener(|_, _, window, cx| {
                Self::locate_android_sdk(window, cx);
            }));
        let clear = chosen.then(|| {
            button("android-sdk-clear", tr("Clear"), false, cx)
                .text_xs()
                .debug_selector(|| "android-sdk-clear".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.put_setting(SDK_PATH, None, window, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .px_3()
            .py_2()
            .child(div().child(tr("Android SDK")))
            .child(div().text_xs().text_color(muted).child(detail))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .children(download)
                    .child(locate)
                    .children(clear),
            )
    }

    /// What agents do with a device: the skill that tells them, and the commands.
    fn emulator_agent_control(&self, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let commands = EXAMPLES.map(|command| {
            div()
                .text_xs()
                .font_family("monospace")
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .px_2()
                .py_1()
                .child(command)
        });
        div()
            .flex()
            .flex_col()
            .child(self.skill_panel(
                "emulator-skill",
                "orcxide-cli",
                "orcxide CLI skill",
                "Enables agents to use orcxide CLI commands, including mobile emulator control.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("Common emulator commands")),
                    )
                    .child(div().text_color(muted).child(tr(
                        "Commands target the active emulator for the current worktree. Coordinates are normalized from 0..1.",
                    )))
                    .children(commands),
            )
    }

    /// The cards under the switches of the page; those that match `sought`, when something is.
    pub(super) fn emulator_cards(&self, sought: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let matches = |words: [&'static str; 2]| {
            sought.is_empty()
                || words
                    .iter()
                    .any(|word| tr(word).to_lowercase().contains(sought))
        };
        let availability = matches(["Emulator availability", "Android SDK"]);
        let agents = self.emulator_settings().enabled
            && matches(["Agent CLI control", "Common emulator commands"]);
        availability
            .then(|| self.emulator_availability(cx).into_any_element())
            .into_iter()
            .chain(agents.then(|| self.emulator_agent_control(cx).into_any_element()))
            .collect()
    }
}
