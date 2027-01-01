//! The question whether a site may use the camera, the microphone, the location and the like.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6:
//! `src/renderer/src/components/browser-pane/page-prompts/browser-site-permission-prompt.ts` and
//! `browser-site-permission-copy.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;

use crate::browser::dialogs::Asked;
use crate::browser::site_permissions::PERMISSIONS;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

impl Workbench {
    /// A site asks: it is put in line, unless the same is in it already.
    pub(super) fn ask_permission(&mut self, tab: String, asked: Asked) {
        self.browser.permissions.push((tab, asked));
    }

    /// Answer the first question of the shown tab, and with it those that ask for the same.
    fn permit(&mut self, decision: Option<bool>, cx: &mut Context<Self>) {
        let Some(first) = self.first_question() else {
            return;
        };
        let (tab, question) = self.browser.permissions.remove(first);
        let mut answered = vec![question.clone()];
        self.browser.permissions.retain(|(of, asked)| {
            let same = *of == tab
                && asked.site == question.site
                && asked.permissions == question.permissions;
            if same {
                answered.push(asked.clone());
            }
            !same
        });
        for asked in answered {
            self.browser.listening.permit(&tab, asked, decision);
        }
        cx.notify();
    }

    fn first_question(&self) -> Option<usize> {
        let shown = &self.browser.shown;
        self.browser
            .permissions
            .iter()
            .position(|(tab, _)| tab == shown)
    }

    /// The question over the page of the shown tab. It takes no key, so that the press that made the page ask does
    /// not answer for the person.
    pub(super) fn permission_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let (_, asked) = &self.browser.permissions[self.first_question()?];
        let theme = cx.theme();
        let title = if asked.site == "file://" {
            tr("This file wants to").to_owned()
        } else {
            let site = asked.site.strip_prefix("https://").unwrap_or(&asked.site);
            trf("{} wants to", &[site])
        };
        let lines = asked.permissions.iter().filter_map(|permission| {
            PERMISSIONS
                .iter()
                .find(|(name, ..)| name == permission)
                .map(|&(.., line)| div().text_color(theme.muted_foreground).child(tr(line)))
        });
        Some(
            div()
                .debug_selector(|| "permission-question".to_owned())
                .flex()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(theme.border)
                .px_2()
                .py_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .children(lines),
                )
                .child(
                    button("permission-block", tr("Block"), false, cx)
                        .debug_selector(|| "permission-block".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.permit(Some(false), cx))),
                )
                .child(
                    button("permission-allow", tr("Allow"), true, cx)
                        .debug_selector(|| "permission-allow".to_owned())
                        .on_click(cx.listener(|this, _, _, cx| this.permit(Some(true), cx))),
                )
                .child(
                    div()
                        .id("permission-close")
                        .debug_selector(|| "permission-close".to_owned())
                        .cursor_pointer()
                        .child(Icon::new(IconName::X).small())
                        .on_click(cx.listener(|this, _, _, cx| this.permit(None, cx))),
                ),
        )
    }
}
