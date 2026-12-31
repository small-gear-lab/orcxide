// The card and its dialog are ported from Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/renderer/src/components/floating-terminal/orchestration/FloatingTerminalOrchestrationCard.tsx
//   src/renderer/src/components/floating-terminal/orchestration/FloatingTerminalOrchestrationDialog.tsx
//   src/renderer/src/components/floating-terminal/orchestration/use-floating-terminal-orchestration-visibility.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Enable orchestration" in the floating terminal, while the skill or the command line is not set up.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;

use super::Workbench;
use crate::i18n::tr;

impl Workbench {
    /// Whether the offer belongs in the floating terminal.
    fn offers_orchestration(&self) -> bool {
        let setup = &self.guide.setup;
        setup.kept_somewhere()
            && setup.kept.orchestration_card_dismissed_at.is_none()
            && !(setup.skills
                && orcxide_core::find_command("orcxide", &self.agent_search_path()).is_some())
    }

    /// The card at the bottom right of the floating terminal.
    pub(super) fn orchestration_card(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.offers_orchestration() {
            return None;
        }
        let dismiss = Button::new("orchestration-card-dismiss")
            .debug_selector(|| "orchestration-card-dismiss".to_owned())
            .ghost()
            .small()
            .label(tr("Dismiss"))
            .on_click(cx.listener(|this, _, _, cx| {
                let at = super::now();
                this.remember_guidance(|kept| kept.orchestration_card_dismissed_at = Some(at));
                cx.notify();
            }));
        let enable = Button::new("orchestration-card-enable")
            .debug_selector(|| "orchestration-card-enable".to_owned())
            .primary()
            .small()
            .label(tr("Enable"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.guide.setup.orchestration_dialog = true;
                cx.notify();
            }));
        Some(
            div()
                .debug_selector(|| "orchestration-card".to_owned())
                .absolute()
                .right_4()
                .bottom_4()
                .w(px(280.))
                .occlude()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Enable orchestration")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr(
                            "Set up the orcxide CLI and agent skill so agents can coordinate through orcxide.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(dismiss)
                        .child(enable),
                ),
        )
    }

    /// The dialog that installs the orchestration skill.
    pub(super) fn orchestration_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.guide.setup.orchestration_dialog {
            return None;
        }
        let close = Button::new("orchestration-dialog-close")
            .debug_selector(|| "orchestration-dialog-close".to_owned())
            .ghost()
            .small()
            .label(tr("Close"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.guide.setup.orchestration_dialog = false;
                // The card goes when the skill is there now.
                this.look_for_skills();
                cx.notify();
            }));
        let installed = if self.guide.setup.skills {
            tr("Installed")
        } else {
            tr("Not installed")
        };
        let panel = self.skill_panel(
            "orchestration-dialog",
            "orchestration",
            "Orchestration skill",
            "Enables agents to hand off context and coordinate work through orcxide.",
            cx,
        );
        let dialog = div()
            .debug_selector(|| "orchestration-dialog".to_owned())
            .w(px(620.))
            .max_h_full()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .pt_3()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("Enable orchestration")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(installed),
                    )
                    .child(div().flex_1())
                    .child(close),
            )
            .child(panel);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p_8()
                .bg(gpui_kit::black().opacity(0.5))
                .child(dialog)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Modifiers, TestAppContext};

    #[gpui_kit::test]
    fn the_floating_terminal_offers_orchestration_until_it_is_dismissed(cx: &mut TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("orcxide-orchestration-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("education.json");
        let (view, cx) = crate::workbench::tests::workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.set_education_file(Some(file.clone()), window, cx);
                this.set_floating(crate::config::FloatingConfig {
                    enabled: true,
                    ..Default::default()
                });
                this.toggle_floating(window, cx);
            });
        });
        cx.run_until_parked();
        let click = |selector: &'static str, cx: &mut gpui_kit::VisualTestContext| {
            let at = cx.debug_bounds(selector).expect("shown").center();
            cx.simulate_click(at, Modifiers::default());
            cx.run_until_parked();
        };
        click("orchestration-card-enable", cx);
        assert!(cx.debug_bounds("orchestration-dialog").is_some());
        click("orchestration-dialog-close", cx);
        assert!(cx.debug_bounds("orchestration-dialog").is_none());
        click("orchestration-card-dismiss", cx);
        assert!(cx.debug_bounds("orchestration-card").is_none());
        let kept = crate::education::load(&file);
        assert!(kept.orchestration_card_dismissed_at.is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}
