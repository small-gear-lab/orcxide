// The card of every provider and the offer to set one up are ported from Orca (https://github.com/stablyai/orca),
// commit e00f8a7b6:
//   src/renderer/src/components/status-bar/usage/UsageRosterPanel.tsx
//   src/renderer/src/components/status-bar/usage/UsageRosterRowSummary.tsx
//   src/renderer/src/components/status-bar/usage/StatusBarUsageEmptyCta.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The usage of every provider on one card, and what stands in the status bar while none is set up.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;

use super::Provider;
use super::view::label;
use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::settings::Section;

impl Workbench {
    pub(in crate::workbench) fn open_roster(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rates.open = None;
        self.rates.of_chat = None;
        self.rates.roster = true;
        self.usage_focus.focus(window, cx);
        for provider in self.listed_providers() {
            self.refresh_usage(provider, false, window, cx);
        }
        cx.notify();
    }

    fn listed_providers(&self) -> Vec<Provider> {
        Provider::ALL
            .into_iter()
            .filter(|&p| self.rates.visible(p, self.has_accounts(p)))
            .collect()
    }

    /// A row for each provider of the status bar; a press on one opens its details.
    pub(super) fn usage_roster(&self, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let rows = self.listed_providers().into_iter().map(|provider| {
            let name = self.selected_account(provider);
            let reading = self
                .rates
                .account(provider, name)
                .and_then(|a| a.reading.as_ref());
            let said = self
                .usage_summary(provider, name)
                .unwrap_or_else(|| match reading {
                    None => tr("Loading usage…").to_owned(),
                    Some(r) if r.failure.is_some() => label(provider, r.failure).to_owned(),
                    Some(_) => tr("No reading yet").to_owned(),
                });
            let plan = reading.and_then(|r| r.plan.clone());
            div()
                .id(("usage-row", provider as u64))
                .debug_selector(move || format!("usage-row-{}", provider.id()))
                .flex()
                .items_center()
                .gap_2()
                .px_1()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().muted))
                .child(div().font_weight(FontWeight::MEDIUM).child(provider.name()))
                .children(plan.map(|plan| div().text_color(muted).child(format!("· {plan}"))))
                .child(div().flex_1())
                .child(said)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_usage(provider, window, cx);
                    this.rates.roster = true;
                }))
        });
        let refresh = div()
            .id("usage-refresh-all")
            .debug_selector(|| "usage-refresh-all".to_owned())
            .cursor_pointer()
            .child(Icon::new(IconName::RefreshCw).size_3())
            .tooltip(|window, cx| Tooltip::new(tr("Refresh")).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                for provider in this.listed_providers() {
                    this.refresh_usage(provider, true, window, cx);
                }
            }));
        let manage = div()
            .id("usage-manage")
            .debug_selector(|| "usage-manage".to_owned())
            .px_1()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|this| this.bg(cx.theme().muted))
            .child(tr("Manage Accounts…"))
            .on_click(cx.listener(|this, _, window, cx| this.connect_accounts(window, cx)));
        self.usage_frame("usage-roster", cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("Usage")))
                    .child(
                        div()
                            .text_color(muted)
                            .child(format!("· {}", tr("all agents"))),
                    )
                    .child(div().flex_1())
                    .child(refresh),
            )
            .child(div().h(px(1.)).flex_none().bg(cx.theme().border))
            .child(div().flex().flex_col().children(rows))
            .child(div().h(px(1.)).flex_none().bg(cx.theme().border))
            .child(manage)
    }

    fn connect_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rates.open = None;
        self.rates.roster = false;
        self.open_settings_at(Section::Accounts, window, cx);
    }

    /// "Configure usage tracking", while no provider is set up and the offer was not put away.
    pub(super) fn usage_offer(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let setup = &self.guide.setup;
        let wanted = self.rates.source.is_some()
            && setup.kept_somewhere()
            && setup.kept.usage_offer_hidden_at.is_none()
            && !Provider::ALL
                .into_iter()
                .any(|p| self.rates.installed(p) || self.has_accounts(p));
        if !wanted {
            return None;
        }
        let said = tr(
            "Connect your AI provider accounts to see their usage in real time and easily switch between accounts.",
        );
        let hide = div()
            .id("usage-offer-hide")
            .debug_selector(|| "usage-offer-hide".to_owned())
            .child(Icon::new(IconName::EyeOff).size_3())
            .tooltip(|window, cx| Tooltip::new(tr("Hide from status bar")).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                let at = crate::workbench::now();
                this.remember_guidance(|kept| kept.usage_offer_hidden_at = Some(at));
                cx.notify();
            }));
        Some(
            div()
                .id("usage-offer")
                .debug_selector(|| "usage-offer".to_owned())
                .flex()
                .items_center()
                .gap_1p5()
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|this| this.bg(cx.theme().muted))
                .tooltip(move |window, cx| Tooltip::new(said).build(window, cx))
                .child(tr("Configure usage tracking"))
                .child(hide)
                .on_click(cx.listener(|this, _, window, cx| this.connect_accounts(window, cx))),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Modifiers, TestAppContext, px, size};

    #[gpui_kit::test]
    fn an_empty_status_bar_offers_to_set_usage_up_until_it_is_put_away(cx: &mut TestAppContext) {
        let root = std::env::temp_dir().join(format!("orcxide-usage-offer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("education.json");
        let (view, cx) = crate::workbench::tests::workbench(cx);
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.set_education_file(Some(file.clone()), window, cx);
                this.set_usage_source(crate::workbench::UsageSource {
                    curl: Vec::new(),
                    codex: Vec::new(),
                    claude_installed: false,
                    codex_installed: false,
                    kimi: None,
                    grok: None,
                    others: super::super::Others::default(),
                });
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("usage-offer").is_some());
        let hide = cx.debug_bounds("usage-offer-hide").expect("hide").center();
        cx.simulate_click(hide, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("usage-offer").is_none());
        assert!(
            crate::education::load(&file)
                .usage_offer_hidden_at
                .is_some()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
