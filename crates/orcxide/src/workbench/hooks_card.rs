// The card is ported from Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/agent-hooks/CliHooksOnCard.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Live agent status is on": said once, when hooks were put into the files of agents.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use super::settings::Section;
use crate::i18n::tr;

impl Workbench {
    /// Show the card, the first time that an installed agent is given hooks.
    pub(super) fn offer_hooks_card(&mut self) {
        if !self.guide.setup.kept_somewhere()
            || self.guide.setup.kept.hooks_card_seen
            || !self.agents.status_hooks
            || self.hook_places.is_none()
        {
            return;
        }
        let search = self.hook_search_path();
        let without = self.agents.without_hooks();
        let hooked = orcxide_core::AGENTS.iter().any(|agent| {
            crate::agent_hooks::speaks(agent.id)
                && !without.iter().any(|id| id == agent.id)
                && agent.installed(&search).is_some()
        });
        if hooked {
            self.guide.setup.hooks_card = true;
            // Said once, whether or not it is answered.
            self.remember_guidance(|kept| kept.hooks_card_seen = true);
        }
    }

    fn close_hooks_card(&mut self, cx: &mut Context<Self>) {
        self.guide.setup.hooks_card = false;
        cx.notify();
    }

    pub(super) fn hooks_card(&self, above: usize, cx: &Context<Self>) -> Option<Div> {
        if !self.guide.setup.hooks_card {
            return None;
        }
        let bottom = px([40., 200., 360., 520.][above.min(3)]);
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .debug_selector(move || id.to_owned())
                .small()
                .label(tr(label))
        };
        let settings = button("hooks-card-settings", "Settings \u{203a} Agents")
            .link()
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_hooks_card(cx);
                this.open_settings_at(Section::Agents, window, cx);
            }));
        let off = button("hooks-card-off", "Turn off")
            .ghost()
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_hooks_card(cx);
                this.put_setting("agents.status_hooks", Some(false.into()), window, cx);
            }));
        let got = button("hooks-card-got-it", "Got it")
            .primary()
            .on_click(cx.listener(|this, _, _, cx| this.close_hooks_card(cx)));
        Some(
            div()
                .debug_selector(|| "hooks-card".to_owned())
                .absolute()
                .right_4()
                .bottom(bottom)
                .w(px(384.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .text_sm()
                .shadow_md()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Live agent status is on")),
                )
                .child(tr(
                    "orcxide set up CLI hooks so you can see when agents are working, waiting for your input, or done.",
                ))
                .child(div().child(settings))
                .child(div().flex().justify_end().gap_2().child(off).child(got)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use gpui_kit::TestAppContext;

    use crate::agent_hooks::Places;

    #[gpui_kit::test]
    fn the_card_is_offered_once_to_who_has_an_agent_with_hooks(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("orcxide-hooks-card-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let bin = root.join("bin");
        fs::create_dir_all(&bin).expect("bin");
        let program = bin.join("gemini");
        fs::write(&program, "#!/bin/sh\n").expect("program");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("mode");
        let file = root.join("education.json");
        let (view, cx) = crate::workbench::tests::workbench(cx);
        let offered = cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.hook_places = Some(Places {
                    home: root.join("home"),
                    config: root.join("home/.config"),
                    variables: std::collections::BTreeMap::new(),
                });
                this.agent_path = Some(bin.clone().into_os_string());
                this.set_education_file(Some(file.clone()), window, cx);
                let first = std::mem::take(&mut this.guide.setup.hooks_card);
                this.set_education_file(Some(file.clone()), window, cx);
                (first, this.guide.setup.hooks_card)
            })
        });
        assert_eq!(offered, (true, false));
        let _ = fs::remove_dir_all(&root);
    }
}
