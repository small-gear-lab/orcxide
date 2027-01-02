// What these actions do follows Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/terminal/keyboard-shortcuts/terminal-workspace-keydown.ts
//   src/main/ipc/app.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Actions for new tabs of each kind, the floating terminal and the window as a whole.

use gpui_kit::*;
use orcxide_core::AGENTS;

use super::keybound::{
    AppZoomIn, AppZoomOut, AppZoomReset, MaximizeFloating, MinimizeFloating, NewAgentTab,
    NewBrowserSplitRight, NewBrowserTab, NewEmulatorTab, NewMarkdownTab, OpenMarkdownTab,
    RenameTab, ToggleFullScreen, ToggleStatusBar,
};
use super::shortcuts::NewTabOfAgent;
use super::{Overlay, Workbench};
use crate::config::{Config, UI_ZOOM};
use crate::groups::{Item, Side};
use crate::i18n::tr;

impl Workbench {
    pub(super) fn on_app_actions(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &NewAgentTab, window, cx| {
            let chosen = this.default_agent_name();
            let launches = this.launches().into_iter();
            let mut launches = launches;
            if let Some(launch) = launches.find(|launch| Some(&launch.name) == chosen.as_ref()) {
                this.start_agent(launch, window, cx);
            }
        }))
        .on_action(cx.listener(|this, of: &NewTabOfAgent, window, cx| {
            let Some(agent) = AGENTS.get(of.0) else {
                return;
            };
            let mut launches = this.launches().into_iter();
            if let Some(launch) = launches.find(|launch| launch.id == Some(agent.id)) {
                this.start_agent(launch, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &NewBrowserTab, window, cx| {
            this.open_browser_tab(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NewEmulatorTab, window, cx| {
            this.open_emulator(window, cx);
        }))
        .on_action(cx.listener(|this, _: &NewBrowserSplitRight, window, cx| {
            this.sync_groups();
            let beside = this.workspace().groups.focused().map(|group| group.id);
            this.open_browser_tab(window, cx);
            if let Some(beside) = beside {
                this.move_to_split(Item::Browser, beside, Side::Right, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &NewMarkdownTab, window, cx| {
            this.add_markdown(None, window, cx);
        }))
        .on_action(cx.listener(|_, _: &OpenMarkdownTab, window, cx| {
            Self::pick_markdown(window, cx);
        }))
        .on_action(cx.listener(|this, _: &RenameTab, window, cx| {
            if let Some(id) = this.tab().map(|tab| tab.id) {
                // The field is on the strip, which a view in front covers.
                this.overlay = None;
                this.rename_tab(id, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &MaximizeFloating, window, cx| {
            if !this.prefs.floating.config.enabled {
                return cx.propagate();
            }
            this.prefs.floating.maximized = !this.prefs.floating.maximized;
            if !this.prefs.floating.open {
                this.toggle_floating(window, cx);
            }
            this.remember();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &MinimizeFloating, window, cx| {
            if this.prefs.floating.open {
                this.toggle_floating(window, cx);
            } else {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|_, _: &ToggleFullScreen, window, _| {
            window.toggle_fullscreen();
        }))
        .on_action(cx.listener(|this, _: &ToggleStatusBar, window, cx| {
            let shown = Config::load()
                .unwrap_or_default()
                .appearance
                .show_status_bar;
            let value = toml_edit::Value::from(!shown);
            this.keep_setting("appearance.show_status_bar", value, window, cx);
        }))
        .on_action(cx.listener(|this, _: &AppZoomIn, window, cx| {
            this.zoom_window(Some(1.0), window, cx);
        }))
        .on_action(cx.listener(|this, _: &AppZoomOut, window, cx| {
            this.zoom_window(Some(-1.0), window, cx);
        }))
        .on_action(cx.listener(|this, _: &AppZoomReset, window, cx| {
            this.zoom_window(None, window, cx);
        }))
    }

    /// Write a setting that a key changes, and leave the keys where they were.
    pub(super) fn keep_setting(
        &mut self,
        key: &str,
        value: toml_edit::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.put_setting(key, Some(value), window, cx);
        if self.overlay != Some(Overlay::Settings) {
            self.focus_active(window, cx);
        }
    }

    /// A step of the zoom of the window, or back to the usual size.
    fn zoom_window(&mut self, steps: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        // A picture that is shown large takes the zoom keys, as Orca's viewer does.
        if self.zoom_chat_picture(steps, cx) {
            return;
        }
        let level = Config::load().unwrap_or_default().appearance.ui_zoom;
        let (lowest, highest, step) = UI_ZOOM;
        let new = steps.map_or(0.0, |steps| {
            steps.mul_add(step, level).clamp(lowest, highest)
        });
        let value = toml_edit::Value::from(f64::from(new));
        self.keep_setting("appearance.ui_zoom", value, window, cx);
    }

    /// Ask for a Markdown file of this machine and open it.
    pub(super) fn pick_markdown(window: &Window, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let extension = path.extension().and_then(|e| e.to_str());
                let markdown = extension.is_some_and(|extension| {
                    ["md", "mdx", "markdown"]
                        .iter()
                        .any(|known| extension.eq_ignore_ascii_case(known))
                });
                if markdown {
                    this.view_file(&path, window, cx);
                } else {
                    let said = tr("Selected file is not a markdown document.");
                    this.sidebar.report(said.to_owned());
                    cx.notify();
                }
                if this.overlay == Some(Overlay::Settings) {
                    this.overlay = None;
                }
            });
        })
        .detach();
    }
}
