//! What plugins add to the window: commands that run in a terminal, and panels that show what a command prints.

use std::process::{Command, Stdio};

use gpui_kit::component::text::TextView;
use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use super::{Overlay, Workbench};
use crate::i18n::tr;
use crate::plugins::Action;

pub(super) struct Panel {
    action: Action,
    /// What the command printed last.
    said: SharedString,
}

impl Workbench {
    pub(super) fn run_plugin_command(
        &mut self,
        action: &Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), vec!["-c".to_owned(), action.run.clone()])),
            working_directory: self.workspace().path.clone(),
        };
        self.overlay = None;
        self.open_tab(options, None, window, cx);
        if let Some(tab) = self.tab_mut() {
            tab.name = Some(action.title.clone());
        }
        self.remember();
    }

    pub(super) fn open_panel(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel = Some(Panel {
            action,
            said: tr("Loading…").into(),
        });
        self.overlay = Some(Overlay::Panel);
        self.cleanup = None;
        self.focus_active(window, cx);
        self.fill_panel(window, cx);
    }

    fn fill_panel(&self, window: &Window, cx: &Context<Self>) {
        let Some(panel) = &self.panel else {
            return;
        };
        let run = panel.action.run.clone();
        let directory = self.workspace().path.clone();
        let running = cx.background_spawn(async move {
            let mut command = Command::new("sh");
            command.args(["-c", &run]).stdin(Stdio::null());
            if let Some(directory) = directory {
                command.current_dir(directory);
            }
            match command.output() {
                Ok(done) if done.status.success() => {
                    String::from_utf8_lossy(&done.stdout).into_owned()
                }
                Ok(done) => String::from_utf8_lossy(&done.stderr).into_owned(),
                Err(error) => error.to_string(),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let said = running.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(panel) = &mut this.panel {
                    panel.said = said.into();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn panel_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(panel) = &self.panel else {
            return div().into_any_element();
        };
        let reload = div()
            .id("panel-reload")
            .cursor_pointer()
            .child(tr("Reload"))
            .on_click(cx.listener(|this, _, window, cx| this.fill_panel(window, cx)));
        div()
            .id("panel")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(panel.action.title.clone())
                    .child(reload),
            )
            .child(
                div()
                    .id("panel-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(TextView::markdown("panel-text", panel.said.clone())),
            )
            .into_any_element()
    }
}
